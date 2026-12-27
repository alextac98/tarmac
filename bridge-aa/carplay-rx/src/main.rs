//! Wireless CarPlay receiver for the dongle. No USB gadget or car-side CarPlay.
use tarmac_config::{self as config, effective_night_mode};
mod display;
use display::CarPlayDisplay as _;
mod maintenance;
mod bluetooth;
mod status_led;
mod pcm;
mod microphone;
mod voice;
mod gps_iap2;
mod calls;
#[cfg(test)]
mod test_phone;
use std::{io::{Error,ErrorKind,IoSlice},sync::Arc,time::{Duration,Instant}};
use async_trait::async_trait;
use catplay_carplay::{carplay_rx::{AirPlayReceiverProfile,AirPlayReceiverSink,sink::{AirPlayServer,AirPlayServerShared}},
 msg::{Display,InfoMessageResponse},rtsp_frame::{RtspError,RtspResult},
 screen::rx::{ScreenReceiverSink,ScreenReceiverSinkBox},video::{AvccConfigExtended,EncodedVideoFrame}};
use catplay_carplay_rx_gadget::CarPlayWirelessGadget;
use catplay_hap::HomekitStorageFile;
use catplay_mfi::MfiDeviceLocal;
use catplay_util::{AsyncShutdown,EventReconciler,EventSleeper};
use tokio::{io::AsyncWriteExt,net::UnixStream};

const PCM_PACKET_BYTES:usize=7680; // 40 ms of 48 kHz stereo PCM16, below aa-phone’s 8192-byte limit
// AltAudio may share either radio sink with a call.
#[derive(Clone,Copy,PartialEq)]
enum CallSink { Media, Voice }
#[derive(Default)]
struct CallState { sink:Option<CallSink>, generation:u64, voice_generation:u64 }
type SharedCall=Arc<std::sync::Mutex<CallState>>;
enum AudioRoute {
 Media(pcm::Player),
 Standard,
 Call{control:std::os::unix::net::UnixDatagram,state:SharedCall,sink:CallSink},
 Guidance{state:SharedCall,generation:u64,dedicated:bool},
}
struct Audio { socket:std::os::unix::net::UnixDatagram, ring:Option<catplay_carplay::audio::RingConsumer<i16>>, rate:u32, channels:usize, out_rate:u32, out_channels:usize, phase:u32, previous:[i16;2], voice:Option<voice::Resampler>, route:AudioRoute, pending:std::collections::VecDeque<Vec<u8>>, pcm_buf:Vec<u8>, dropped:u64, gaps:u64, last_pcm:Option<Instant> }
impl Drop for AudioRoute {
 fn drop(&mut self){
  // A TEARDOWN can be followed by silence. Restore media handling even
  // if the phone never opens another primary stream.
  if let Self::Call{control,state,..}=self {
   if let Err(e)=control.send(&[0x34]){log::warn!("CP_CALL_END {e}");}
   state.lock().unwrap().sink=None;
  }
 }
}
impl catplay_carplay::audio::AudioPlayer for Audio {
 type Sample=i16;
 fn init(&mut self,ring:catplay_carplay::audio::RingConsumer<i16>,format:catplay_carplay::audio::AudioStreamBasicDescription)->RtspResult<()>{
  if format.channels_per_frame<1||format.channels_per_frame>2||format.sample_rate<8000{return Err(RtspError::NotSupported);}
  self.rate=format.sample_rate;self.channels=format.channels_per_frame as usize;self.ring=Some(ring);
  log::info!("AUDIO_PCM input_rate={} channels={} output={}/{}",self.rate,self.channels,self.out_rate,if self.out_channels==1{"mono"}else{"stereo"});Ok(())
 }
 fn on_event(&mut self,event:catplay_carplay::audio::AudioPlayerEvent){
  use catplay_carplay::audio::{AudioPlayerEvent,RingSegment};
  if let AudioRoute::Media(media)=&self.route {
   if event==AudioPlayerEvent::Stop {media.stop(&self.socket);}
   else if event!=AudioPlayerEvent::AddedDataToRing {media.event(event);}
  }
  match event {
   AudioPlayerEvent::Start | AudioPlayerEvent::Pause | AudioPlayerEvent::Stop | AudioPlayerEvent::Anchor=>{self.last_pcm=None;return;},
   AudioPlayerEvent::AddedDataToRing=>{},
  }
  let mut pcm=std::mem::take(&mut self.pcm_buf);
  pcm.clear();
  let out_frame_bytes=self.out_channels*2;
  let mut first_frame=0;
  if let Some(ring)=&mut self.ring {
   // CatPlay advances this position from RTP timestamps, including missed
   // frames. It is independent of the time our socket write succeeds.
   let stat=ring.stat();
   let mut input_frame=(stat.consumed/self.channels) as u64;
   first_frame=pcm::output_frame(input_frame,self.rate);
   // A gap can span the entire ring. Consume its logical length once so
   // the fresh audio after it is available in this callback.
   let timed=matches!(self.route,AudioRoute::Media(_));
   let read=if timed {stat.readable}else{16384};
   for segment in ring.iter_segments(read,false){
    input_frame+=(segment.len()/self.channels) as u64;
    let samples=match segment {
     RingSegment::Data(samples)=>samples,
     RingSegment::Gap(count)|RingSegment::Overflow(count)=>{
      // Preserve brief holes in the RTP timeline without accumulating long outages.
      let missing=count/self.channels;
      // Never restart playout on synthetic silence after a long break.
      let frames=if timed&&missing>self.rate as usize/2 {0}else{missing.min(self.rate as usize/20)};
      let silence=if let Some(voice)=&mut self.voice {
       voice.gap(frames)
      }else{
       let phase=self.phase as usize+frames*self.out_rate as usize;
       self.phase=(phase%self.rate as usize) as u32;
       phase/self.rate as usize
      };
      pcm.resize(pcm.len()+silence*out_frame_bytes,0);
      if let AudioRoute::Media(media)=&self.route && count/self.channels>frames {
       // Send at most 50 ms of actual silence. Carry the rest as a jump
       // in the next block's timestamp instead of compressing the timeline.
       media.push(first_frame,&pcm);
       pcm.clear();
       first_frame=pcm::output_frame(input_frame,self.rate);
       self.phase=(input_frame*48_000%u64::from(self.rate)) as u32;
      }
      self.previous=[0;2];
      self.gaps+=1;
      if self.gaps.is_power_of_two(){
       eprintln!("CP_AUDIO_GAP gaps={} missing_samples={count} hz={} channels={}",self.gaps,self.rate,self.channels);
      }
      continue;
     }
     RingSegment::Underflow(_)=>continue,
    };
    if let Some(voice)=&mut self.voice {
     voice.process(samples.iter().copied(),|sample|{
      for _ in 0..self.out_channels{pcm.extend_from_slice(&sample.to_le_bytes());}
     });
    }else if self.rate==self.out_rate&&self.channels==self.out_channels{
     pcm.reserve(samples.len()*2);
     for &sample in samples{pcm.extend_from_slice(&sample.to_le_bytes());}
     if let Some(tail)=samples.chunks_exact(self.channels).last(){self.previous=[tail[0],tail[self.channels-1]];}
    }else if self.rate==48000&&self.channels==2&&self.out_rate==16000&&self.out_channels==1{
     // Exact 3:1 stereo->mono boxcar decimation for AA Guidance (16 kHz mono).
     pcm.reserve((samples.len()/6)*2);
     for group in samples.chunks_exact(6){
      let sum:i32=group.iter().map(|&s|i32::from(s)).sum();
      let mono=(sum/6) as i16;
      pcm.extend_from_slice(&mono.to_le_bytes());
     }
     if let Some(tail)=samples.chunks_exact(2).last(){self.previous=[tail[0],tail[1]];}
    }else{
     for frame in samples.chunks_exact(self.channels){let current=[frame[0],frame[self.channels-1]];
      self.phase+=self.out_rate;while self.phase>=self.rate{self.phase-=self.rate;let f=1.0-self.phase as f64/self.out_rate as f64;
       if self.out_channels==1{
        let prev_m=(i32::from(self.previous[0])+i32::from(self.previous[1])) as f64*0.5;
        let curr_m=(i32::from(current[0])+i32::from(current[1])) as f64*0.5;
        let sample=(prev_m+(curr_m-prev_m)*f) as i16;
        pcm.extend_from_slice(&sample.to_le_bytes());
       }else{
        for ch in 0..2{let sample=(self.previous[ch] as f64+(current[ch] as f64-self.previous[ch] as f64)*f) as i16;pcm.extend_from_slice(&sample.to_le_bytes());}
       }
      }self.previous=current;
     }
    }
   }
  }
  if !pcm.is_empty(){
   let now=Instant::now();
   if let Some(previous)=self.last_pcm.replace(now){
    let gap=now.duration_since(previous);
    if gap>=Duration::from_millis(550){
     log::warn!("AUDIO_SOURCE_GAP gap_ms={} pcm_bytes={}",gap.as_millis(),pcm.len());
    }
   }
  }
  if let AudioRoute::Media(media)=&self.route{
   media.push(first_frame,&pcm);
   self.pcm_buf=pcm;
   return;
  }
  // Drain the ring above even when a call owns the prompt's destination.
  // Serialize sends with call setup so blocked prompts cannot outlive it.
  let shared;
  let _guard=if let AudioRoute::Guidance{state,generation,dedicated}=&mut self.route {
   shared=state.clone();
   let call=shared.lock().unwrap();
   // There may have been no callback during the entire call.
   let current=if *dedicated {call.voice_generation}else{call.generation};
   if *generation!=current {
    self.pending.clear();
    *generation=current;
   }
   if call.sink.is_some_and(|sink|!*dedicated || sink==CallSink::Voice) {self.pcm_buf=pcm;return;}
   Some(call)
  }else{None};
  // A small AA speech window can block for much longer than a call can
  // tolerate. Timestamp before queueing so the bridge can skip stale speech.
  let speech=matches!(self.route,AudioRoute::Call{sink:CallSink::Voice,..});
  let limit=if speech {self.out_rate as usize*out_frame_bytes/25}else{PCM_PACKET_BYTES};
  let mut packet=[0u8;8+PCM_PACKET_BYTES];
  if speech {packet[..8].copy_from_slice(&pcm::now_us().to_be_bytes());}
  self.flush_pending();
  for chunk in pcm.chunks(limit){
   let chunk=if speech {
    packet[8..8+chunk.len()].copy_from_slice(chunk);
    &packet[..8+chunk.len()]
   }else{chunk};
   if self.pending.is_empty(){
    match self.socket.send(chunk){
     Ok(n) if n==chunk.len()=>continue,
     Err(e) if e.kind()==std::io::ErrorKind::WouldBlock=>{},
     result=>{log::warn!("AUDIO_PCM write failed: {result:?}");self.pcm_buf=pcm;return;},
    }
   }
   self.enqueue(chunk);
  }
  self.flush_pending();
  self.pcm_buf=pcm;
 }
}
impl Audio {
 fn enqueue(&mut self,chunk:&[u8]){
  // During AA pre-roll (450 ms), small PCM packets can exhaust a queue
  // sized for AAC blocks. Pack only already-blocked stereo data. Normal
  // playback still sends each packet immediately, without waiting to fill.
  if self.out_rate==48000 && self.out_channels==2
   && !matches!(self.route,AudioRoute::Call{sink:CallSink::Voice,..})
   && let Some(tail)=self.pending.back_mut()
   && tail.len()+chunk.len()<=PCM_PACKET_BYTES {
    tail.extend_from_slice(chunk);
    return;
  }
  if self.pending.len()>=16 {
   self.pending.pop_front();
   self.dropped+=1;
   if self.dropped.is_power_of_two(){eprintln!("CP_AUDIO_DROP blocks={} hz={} channels={}",self.dropped,self.rate,self.channels);}
  }
  self.pending.push_back(chunk.to_vec());
 }
 fn flush_pending(&mut self){
  while let Some(chunk)=self.pending.front(){
   match self.socket.send(chunk){
    Ok(n) if n==chunk.len()=>{self.pending.pop_front();},
    Err(e) if e.kind()==std::io::ErrorKind::WouldBlock=>break,
    result=>{log::warn!("AUDIO_PCM write failed: {result:?}");self.pending.clear();break;}
   }
  }
 }
}
struct Screen { first_frame:Arc<std::sync::atomic::AtomicBool>, pipe:UnixStream, start:Instant, config:Option<AvccConfigExtended>, last_slow:Option<Instant>, airplay_control:Option<String>, frames:u64 }
#[async_trait]
impl ScreenReceiverSink for Screen {
 async fn init(&mut self)->RtspResult<()>{Ok(())}
 async fn set_avcc_config(&mut self,c:AvccConfigExtended)->RtspResult<()>{
  if c.hevc{
   eprintln!("SCREEN_ERR unexpected HEVC config {}x{}",c.width,c.height);
   return Err(RtspError::UnexpectedState("AA bridge currently requires H264".into()));
  }
  if let Some(ctrl)=&self.airplay_control {
   eprintln!("AIRPLAY_VIDEO_CONFIG {}x{}",c.width,c.height);
   if let Ok(s)=std::os::unix::net::UnixDatagram::unbound(){let _=s.set_nonblocking(true);let _=s.send_to(&[5],ctrl);}
  }else{
   if self.config.as_ref()!=Some(&c) {
    eprintln!("CP_VIDEO_CONFIG size={}x{} radio={:?}",c.width,c.height,display_size());
   }
  }
  self.config=Some(c);Ok(())
 }
 async fn process_frame(&mut self,f:EncodedVideoFrame)->RtspResult<()>{
  if let Some(c)=f.config{self.set_avcc_config(c).await?;}
  let parameters=self.config.as_ref().map_or(&[][..],|c|c.avcc.sps_pps.as_slice());
  // ScreenReceiver normally supplies Annex-B. Reject unexpected formats explicitly.
  if !f.data.starts_with(&[0,0,0,1])&&!f.data.starts_with(&[0,0,1]){
   eprintln!("SCREEN_ERR non-annexb len={}",f.data.len());
   return Err(RtspError::UnexpectedState("Expected Annex-B CarPlay frame".into()));
  }
  let length=parameters.len()+f.data.len();
  if length>1024*1024{
   eprintln!("SCREEN_ERR frame too large bytes={length}");
   return Err(RtspError::UnexpectedState("Video frame exceeds 1 MiB".into()));
  }
  let stamp=f.pts.0.saturating_duration_since(self.start).as_micros() as u64;
  let mut header=[0u8;12];header[..4].copy_from_slice(&(length as u32).to_be_bytes());header[4..].copy_from_slice(&stamp.to_be_bytes());
  let mut slices=[IoSlice::new(&header),IoSlice::new(parameters),IoSlice::new(&f.data)];
  let mut pending=&mut slices[..];
  let started=Instant::now();
  tokio::time::timeout(Duration::from_secs(5),async {
   while !pending.is_empty(){
    let written=self.pipe.write_vectored(pending).await?;
    if written==0{return Err(Error::from(ErrorKind::WriteZero));}
    IoSlice::advance_slices(&mut pending,written);
   }
   Ok(())
  }).await.map_err(|_|{eprintln!("SCREEN_ERR write timeout bytes={length}");RtspError::Timeout})?.map_err(|e|{eprintln!("SCREEN_ERR write closed: {e}");RtspError::Closed})?;
  self.frames+=1;
  if self.frames==1 && self.airplay_control.is_none(){
   self.first_frame.store(true,std::sync::atomic::Ordering::Release);
   eprintln!("CP_VIDEO_FIRST_FRAME bytes={length} screen_ms={}",self.start.elapsed().as_millis());
  }
  if self.airplay_control.is_some()&&(self.frames==1||self.frames.is_multiple_of(150)){
   eprintln!("AIRPLAY_VIDEO_FRAME n={} bytes={length}",self.frames);
  }
  let elapsed=started.elapsed();
  if elapsed>=Duration::from_millis(33)&&self.last_slow.is_none_or(|last|last.elapsed()>=Duration::from_secs(1)){
   self.last_slow=Some(Instant::now());
   eprintln!("VIDEO_RELAY_SLOW bytes={length} wait_ms={}",elapsed.as_millis());
  }
  log::debug!("CarPlay frame bytes={length} pts_us={stamp}");Ok(())
 }
}
impl AsyncShutdown for Screen {}
fn display_size()->(u16,u16) {
 let g=display::Geometry::read(&std::env::var("AA_VIDEO_SOCKET").unwrap_or_default()).unwrap_or_default();
 (g.width,g.height)
}
const DISPLAY_UUID: &str = "92EF87D8-88E6-48CD-83A0-7498C886774C";
fn touch_device(w:u16,h:u16)->catplay_carplay::msg::HidDevice {
 catplay_carplay::msg::HidDevice {display_uuid:DISPLAY_UUID.into(),name:"Bridge touchscreen".into(),uuid:"B9B32748-EDAB-494A-A3F1-65A16450C1DE".into(),hid_descriptor:catplay_hid::TouchScreenSingleReport::descriptor(w-1,h-1).to_vec().into(),..Default::default()}
}
fn media_device()->catplay_carplay::msg::HidDevice {
 // Keep the original report indices, then extend the consumer array with
 // volume up/down, mute, stop, rewind and fast forward.
 let base=catplay_hid::MediaButtonsReport::descriptor();
 let mut descriptor=base[..33].to_vec();
 descriptor[9]=12;
 for usage in [0xe9,0xea,0xe2,0xb7,0xb4,0xb3] {
  descriptor.extend_from_slice(&[0x0a,usage,0]);
 }
 descriptor.extend_from_slice(&base[33..]);
 catplay_carplay::msg::HidDevice {
  name:"Bridge media buttons".into(),
  display_uuid:DISPLAY_UUID.into(),
  uuid:"33846C13-C691-4746-A77B-A44A77686485".into(),
  hid_descriptor:descriptor.into(),
  ..Default::default()
 }
}
// Some radios only send key-down. Keep the release timer in the input
// loop so it cannot race a later press on another runtime worker.
#[derive(Default)]
struct MediaKey {
 pressed:u8,
 release:Option<tokio::time::Instant>,
}
impl MediaKey {
 fn report(&mut self,state:u8,mut send:impl FnMut(u8)){
  // Consecutive identical consumer reports are one held button to HID.
  // A fast turn of a volume knob needs a new press for every detent.
  if matches!(state,7|8)&&self.pressed==state{send(0);}
  send(state);
  self.pressed=state;
  self.release=(state!=0).then(||tokio::time::Instant::now()+Duration::from_millis(50));
 }
 async fn wait_for_release(&self){
  match self.release{
   Some(at)=>tokio::time::sleep_until(at).await,
   None=>std::future::pending().await,
  }
 }
}
fn telephony_device() -> catplay_carplay::msg::HidDevice {
 catplay_carplay::msg::HidDevice {
  name:"Bridge call controls".into(),
  display_uuid:DISPLAY_UUID.into(),
  uuid:"E36D240B-BF27-4619-8097-77456EDFB851".into(),
  hid_descriptor:catplay_hid::TelephonyButtonsReport::descriptor().into(),
  ..Default::default()
 }
}
fn knob_device() -> catplay_carplay::msg::HidDevice {
 catplay_carplay::msg::HidDevice {
  name:"Bridge rotary controls".into(),
  display_uuid:DISPLAY_UUID.into(),
  uuid:"A038A344-6236-457E-B6BD-0BA703E937AD".into(),
  hid_descriptor:catplay_hid::KnobReport::descriptor().into(),
  ..Default::default()
 }
}
static TOUCH_GENERATION:std::sync::atomic::AtomicU32=std::sync::atomic::AtomicU32::new(0);
static ACTIVE_CARPLAY_SESSIONS:std::sync::atomic::AtomicU32=std::sync::atomic::AtomicU32::new(0);
fn configure_night_mode(info:&mut InfoMessageResponse,theme:&str,socket:&str)->Option<bool>{
 let mode=effective_night_mode(theme,config::radio_night(format!("{socket}.night")));
 info.night_mode=mode.map(Into::into);
 eprintln!("CP_NIGHT_MODE phase=info theme={theme} mode={}",config::mode_label(mode));
 mode
}
fn parse_bluetooth_mac(raw:&str)->Option<String>{
 let mac=raw.trim();
 if mac.len()!=17{return None;}
 for (i,b) in mac.bytes().enumerate(){
  if i%3==2{if b!=b':'{return None;}}
  else if !b.is_ascii_hexdigit(){return None;}
 }
 Some(mac.to_ascii_uppercase())
}
fn car_bluetooth_mac(socket:&str)->Option<String>{
 parse_bluetooth_mac(&std::fs::read_to_string(format!("{socket}.btmac")).ok()?)
}
fn guidance_format(socket:&str)->Option<(u32,usize)>{
 let text=std::fs::read_to_string(format!("{socket}.guidance.fmt")).ok()?;
 let mut nums=text.split_whitespace();
 let rate=nums.next()?.parse().ok()?;
 let channels=nums.next()?.parse().ok()?;
 (matches!(rate,16000|48000)&&matches!(channels,1|2)&&nums.next().is_none()).then_some((rate,channels))
}
struct Receiver { call_state:SharedCall, projection:display::Projection, socket:String, session:Option<maintenance::Session>, input_task:Option<tokio::task::JoinHandle<()>>, touch_generation:Option<u32>, handle:Option<catplay_carplay::carplay_rx::AirPlayReceiverHandleRef>, session_active:bool, mfi:Option<catplay_mfi::MfiDeficeRef>, gps:gps_iap2::GpsHub, is_airplay:bool }
impl Receiver {
 // An early /info can arrive before SETUP. Once admitted, use exactly the
 // same snapshot for HID, feature negotiation and every /info response.
 fn geometry(&self)->display::Geometry {
  self.session.as_ref().map(|session|session.display)
   .or_else(||display::Geometry::read(&self.socket)).unwrap_or_default()
 }
}
fn audio_encoding(codec:catplay_carplay::msg::AudioFormat)->(&'static str,u8){
 use catplay_carplay::msg::AudioFormat as F;
 match codec {
  F::PCM_8000_MONO | F::PCM_16000_MONO | F::PCM_24000_MONO | F::PCM_32000_MONO |
  F::PCM_48000_MONO | F::PCM_48000_STEREO | F::PCM_44100_STEREO => ("pcm",1),
  F::AAC_LC_48000_STEREO | F::AAC_LC_44100_STEREO => ("aac",2),
  F::OPUS_16000_MONO | F::OPUS_24000_MONO | F::OPUS_48000_MONO => ("opus",3),
  _ => ("other",0),
 }
}
// Calibration describes only measured downstream delay. The negotiated
// RTP latency is already in the playback clock and must not be added again.
fn media_output_latency()->Option<u64>{
 let ms=std::env::var("AA_MEDIA_OUTPUT_LATENCY_MS").ok()?.parse::<u64>().ok()?;
 if ms>1000{return None;}
 eprintln!("CP_AUDIO_TIMING output_ms={ms}");
 Some(ms*1000)
}
fn configure_audio(info:&mut InfoMessageResponse,pcm_music:bool,pcm_calls:bool,output_latency:Option<u64>){
  use catplay_carplay::msg::{AudioFormat,StreamType,AudioType};
  // MainHighAudio Media is AAC. MainAudio Media already advertises PCM.
  // Keep the music preference independent of voice and guidance.
  if pcm_music {
   info.audio_formats.retain(|f| !(f.stream_type==StreamType::MainHighAudio && f.audio_type==Some(AudioType::Media)));
   info.audio_latencies.retain(|f| !(f.stream_type==Some(StreamType::MainHighAudio) && f.audio_type==Some(AudioType::Media)));
  }
  // The iPhone can use the output latency to schedule local video.
  if let Some(us)=output_latency {
   for latency in &mut info.audio_latencies {
    if matches!(latency.stream_type,Some(StreamType::MainAudio|StreamType::MainHighAudio))
      && latency.audio_type==Some(AudioType::Media) {
     latency.output_latency_micros=Some(us);
    }
   }
  }
  for fmt in &mut info.audio_formats {
   if pcm_calls && fmt.stream_type==StreamType::MainAudio && fmt.audio_type==Some(AudioType::Telephony) {
    // The same format carries the caller and our microphone. Preserve all
    // advertised PCM rates and leave speech recognition and guidance alone.
    let pcm=AudioFormat::PCM_16000_MONO|AudioFormat::PCM_24000_MONO|AudioFormat::PCM_32000_MONO;
    for formats in [&mut fmt.audio_input_formats,&mut fmt.audio_output_formats].into_iter().flatten(){
     *formats &= pcm;
    }
   }
   // Prefer native 48 kHz stereo to avoid 44.1->48 kHz resampling on the Pi CPU.
   if let Some(out)=&mut fmt.audio_output_formats {
    if out.contains(AudioFormat::PCM_48000_STEREO) {
     out.remove(AudioFormat::PCM_44100_STEREO);
    }
    if out.contains(AudioFormat::AAC_LC_48000_STEREO) {
     out.remove(AudioFormat::AAC_LC_44100_STEREO);
    }
   }
  }
}
fn configure_carplay_display(info:&mut InfoMessageResponse,options:&config::Options,geometry:display::Geometry,view_enabled:bool){
 info.hid_devices.push(touch_device(geometry.width,geometry.height));
 info.hid_devices.push(media_device());
 info.hid_devices.push(telephony_device());
 info.hid_devices.push(knob_device());
 info.displays=vec![geometry.carplay_display(options,view_enabled)];
}
fn configure_oem_icon(info:&mut InfoMessageResponse,options:&config::Options){
 use std::hash::{Hash,Hasher};
 let name=config::oem_name();
 let (logo,source)=config::logo();
 let icons=config::projection_icons(&logo);
 let mut revision=std::collections::hash_map::DefaultHasher::new();
 name.hash(&mut revision);icons.hash(&mut revision);format!("{options:?}").hash(&mut revision);
 info.firmware_revision=format!("Tarmac-{:016x}",revision.finish());
 let digest=openssl::sha::sha256(&logo);
 let fingerprint=digest[..8].iter().map(|byte|format!("{byte:02x}")).collect::<String>();
 eprintln!("CP_OEM_ARTWORK source={source} label={name:?} sha256_prefix={fingerprint} visible={} sizes={:?}",
  options.return_button,icons.iter().map(|(size,image)|(*size,image.len())).collect::<Vec<_>>());
 info.oem_icon=None;
 info.oem_icon_label=Some(name);
 info.oem_icon_visible=options.return_button.into();
 info.oem_icons=icons.into_iter().map(|(size,image)|catplay_carplay::msg::OemIcon{
  image_data:image.into(),width_pixels:size,height_pixels:size,prerendered:true.into()
 }).collect();
}
impl Drop for Receiver {fn drop(&mut self){
 if self.session_active{
  ACTIVE_CARPLAY_SESSIONS.fetch_sub(1,std::sync::atomic::Ordering::SeqCst);
 }
 if let Some(task)=self.input_task.take(){task.abort();}
 if self.is_airplay && self.handle.is_some(){
  let _=std::fs::remove_file(format!("{}.airplay",self.socket));
  if let Ok(s)=std::os::unix::net::UnixDatagram::unbound(){let _=s.set_nonblocking(true);let _=s.send_to(&[4],format!("{}.control",self.socket));}
  eprintln!("AIRPLAY_SESSION_END");
 }else if self.touch_generation.is_some_and(|g|TOUCH_GENERATION.load(std::sync::atomic::Ordering::SeqCst)==g){
  self.projection.finish(self.session_active);
  let _=std::fs::remove_file(format!("{}.touch",self.socket));
  if let Ok(s)=std::os::unix::net::UnixDatagram::unbound(){let _=s.set_nonblocking(true);let _=s.send_to(&[4],format!("{}.control",self.socket));}
 }
}}
#[async_trait]
impl AirPlayReceiverSink for Receiver {
 fn init(&mut self,handle:catplay_carplay::carplay_rx::AirPlayReceiverHandleRef)->RtspResult<()>{
  self.session=Some(maintenance::Session::admit(&self.socket,std::path::Path::new(maintenance::MAINTENANCE)).map_err(|e|{
   log::warn!("RADIO_SESSION_REFUSED {e}");
   RtspError::Closed
  })?);
  self.handle=Some(handle.clone());
  if self.is_airplay {
   if !self.session_active{
    self.session_active=true;
    ACTIVE_CARPLAY_SESSIONS.fetch_add(1,std::sync::atomic::Ordering::SeqCst);
   }
   let _=std::fs::write(format!("{}.airplay",self.socket),"active\n");
   if let Ok(s)=std::os::unix::net::UnixDatagram::unbound(){let _=s.set_nonblocking(true);let _=s.send_to(&[5],format!("{}.control",self.socket));}
   eprintln!("AIRPLAY_SESSION_START");
   return Ok(());
  }
  let path=format!("{}.touch",self.socket);
  // A previous CarPlay session may have left its Unix socket pathname behind.
  let generation=TOUCH_GENERATION.fetch_add(1,std::sync::atomic::Ordering::SeqCst)+1;
  if let Some(parent)=std::path::Path::new(&path).parent() { let _=std::fs::create_dir_all(parent); }
  let _=std::fs::remove_file(&path);
  let input=tokio::net::UnixDatagram::bind(&path).map_err(|err|{
   log::error!("TOUCH_SOCKET_BIND_FAILED path={path}: {err}");
   RtspError::Closed
  })?;
  self.touch_generation=Some(generation);
  eprintln!("CP_INIT input socket ready");
  let gps=self.gps.clone();
  let geometry=self.geometry();
  let first_frame=self.projection.first_frame.clone();
  let lighting=self.projection.lighting.clone();
  let night_file=format!("{}.night",self.socket);
  let control_path=format!("{}.control",self.socket);
  let call_audio=self.call_state.clone();
  self.input_task=Some(tokio::spawn(async move {
   let _guard=path;

   use catplay_carplay::msg::{Command, CommandRequestSiri, CommandSetNightMode, SiriAction};
   let mut packet=[0u8;64];
   let mut siri_pressed=false;
   let mut knob_buttons=0;
   let mut media_key=MediaKey::default();
   let mut tel_release:Option<tokio::task::JoinHandle<()>>=None;
   let mut call_button=calls::CallButton::default();
   let phone_play_pause=config::phone_play_pause();
   let mut phone_status=gps.call_state.subscribe();
   let mut call_cleared=false;
   let mut siri_release:Option<tokio::task::JoinHandle<()>>=None;
   let (w,h)=(geometry.width,geometry.height);
   let touch_hid=touch_device(w,h);
   let media_hid=media_device();
   let telephony_hid=telephony_device();
   let knob_hid=knob_device();
   // The AA sender suppresses duplicate samples. Recheck the retained
   // value after video starts even if the only event came during SETUP.
   // This also picks up live owner overrides and missed datagrams.
   let mut refresh=tokio::time::interval(Duration::from_secs(1));
   refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
   loop {
    let n=tokio::select! {
     result=input.recv(&mut packet)=>match result {Ok(n)=>n,Err(_)=>break},
     _=media_key.wait_for_release()=>{packet[..2].copy_from_slice(&[0x20,0]);2},
     key=call_button.wait_for_decision()=>{packet[..2].copy_from_slice(&[0x21,key]);2},
     _=phone_status.changed()=>0,
     _=refresh.tick()=>0,
    };
    if TOUCH_GENERATION.load(std::sync::atomic::Ordering::SeqCst)!=generation{break;}
    if n==0 || (n==2 && packet[0]==0x26) {
     // Refresh a live call in case the AA bridge restarted. The bridge
     // filters duplicates. Retry clearing until the local send succeeds.
     let state=phone_status.borrow_and_update().status.radio_state();
     if state!=0 || !call_cleared {
      call_cleared=input.try_send_to(&[0x32,state],&control_path).is_ok() && state==0;
     }
     let ready=first_frame.load(std::sync::atomic::Ordering::Acquire);
     let theme=config::options().theme;
     let latest=effective_night_mode(&theme,config::radio_night(&night_file));
     if let Some(night)=lighting.change(ready,latest){
      handle.send_command_and_forget(Command::SetNightMode(CommandSetNightMode{night_mode:night}));
      eprintln!("CP_NIGHT_MODE phase=live theme={theme} mode={}",config::mode_label(latest));
     }
     continue;
    }
    // The AA sender asks for a fresh IDR after the head unit dropped or refused frames.
    if n==1&&packet[0]==0x10{handle.request_keyframe();log::info!("KEYFRAME requested by AA sender");continue;}
    if n==29&&packet[0]==0x27{
     if let Some(loc)=gps_iap2::CarLocation::from_packet(&packet[..n]){gps.on_location(loc);}
     continue;
    }
    if n==6&&packet[0]==0x28{
     if let Some(speed)=gps_iap2::parse_speed_packet(&packet[..n]){gps.on_speed(speed);}
     continue;
    }
    if n==2 {
     let state=packet[1];
     if state!=0 {eprintln!("CP_INPUT type=0x{:02x} state={state}",packet[0]);}
     let now=Instant::now();
     match packet[0] {
      0x20 if state<=12 => {
       media_key.report(state,|button|handle.send_hid_report(Instant::now(),&media_hid,&[button]));
      }
      0x21 => {
       let phone=phone_status.borrow();
       let current=phone.status.with_audio(call_audio.lock().unwrap().sink.is_some());
       let key=match call_button.press(state,current,phone_play_pause,now){
        Some(calls::Button::SetHold(hold))=>{
         let sent=phone.set_hold(hold);
         eprintln!("CP_CALL_HOLD hold={} sent={}",u8::from(hold),u8::from(sent));
         continue;
        }
        Some(calls::Button::OpenPhone)=>{
         // Resume the existing projection if the dashboard is in front.
         let _=input.try_send_to(&[5],&control_path);
         handle.request_ui("mobilephone:");
         eprintln!("CP_CALL_OPEN_PHONE");
         continue;
        }
        Some(calls::Button::Media(key))=>{
         if key==catplay_hid::MediaButton::PlayPause{eprintln!("CP_CALL_PLAY_PAUSE");}
         media_key.report(u8::from(key),|button|handle.send_hid_report(Instant::now(),&media_hid,&[button]));
         continue;
        }
        Some(calls::Button::Phone(key))=>key,
        None=>continue,
       };
       let button=u8::from(key);
       if matches!(button,1..=3){
        eprintln!("CP_CALL_HID button={button} tracked={}",u8::from(current.radio_state()!=0));
       }
       if let Some(t)=tel_release.take(){t.abort();}
       handle.send_hid_report(now,&telephony_hid,&[button]);
       if button!=0 {
        let h2=handle.clone();let device=telephony_hid.clone();
        tel_release=Some(tokio::spawn(async move{
         tokio::time::sleep(Duration::from_millis(50)).await;
         h2.send_hid_report(Instant::now(),&device,&[0]);
        }));
       }
      }
      0x22 if state==2 => {
       // Uconnect VP2 VR long-press arrives without release: Prewarm -> ButtonDown -> ButtonUp.
       if let Some(t)=siri_release.take(){t.abort();}
       siri_pressed=false;
       handle.send_command_and_forget(Command::RequestSiri(CommandRequestSiri{siri_action:SiriAction::Prewarm}));
       handle.send_command_and_forget(Command::RequestSiri(CommandRequestSiri{siri_action:SiriAction::ButtonDown}));
       let h2=handle.clone();
       siri_release=Some(tokio::spawn(async move{
        tokio::time::sleep(Duration::from_millis(50)).await;
        h2.send_command_and_forget(Command::RequestSiri(CommandRequestSiri{siri_action:SiriAction::ButtonUp}));
       }));
      }
      0x22 if state<=1 && siri_pressed!=(state==1) => {
       if let Some(t)=siri_release.take(){t.abort();}
       siri_pressed=state==1;
       if siri_pressed {
        handle.send_command_and_forget(Command::RequestSiri(CommandRequestSiri{siri_action:SiriAction::Prewarm}));
       }
       let siri_action=if siri_pressed {SiriAction::ButtonDown} else {SiriAction::ButtonUp};
       handle.send_command_and_forget(Command::RequestSiri(CommandRequestSiri{siri_action}));
      }
      0x23 if matches!(state,0|1|2|4) => {
       knob_buttons=state;
       handle.send_hid_report(now,&knob_hid,&[knob_buttons,0,0,0]);
      }
      0x24 if state<=4 => {
       let (x,y)=match state {1=>(0,-127i8),2=>(0,127),3=>(-127,0),4=>(127,0),_=>(0,0)};
       handle.send_hid_report(now,&knob_hid,&[knob_buttons,x as u8,y as u8,0]);
      }
      0x25 => handle.send_hid_report(now,&knob_hid,&[knob_buttons,0,0,state]),
      _=>{}
     }
     continue;
    }
    if n!=5||packet[0]>1{continue;}
    let x=u16::from_le_bytes([packet[1],packet[2]]);let y=u16::from_le_bytes([packet[3],packet[4]]);
    if x>=w||y>=h{continue;}
    handle.send_hid_report(Instant::now(),&touch_hid,&packet[..5]);
    log::debug!("TOUCH sent pressed={} x={x} y={y}",packet[0]);
   }
  }));Ok(())
 }

 async fn on_record(&mut self)->RtspResult<()>{
  if !self.session_active{
   self.session_active=true;
   ACTIVE_CARPLAY_SESSIONS.fetch_add(1,std::sync::atomic::Ordering::SeqCst);
  }
  // /info already carries the initial night mode. Sending SetNightMode
  // before replying to RECORD was rejected with HTTP 400 by the phone.
  if !self.is_airplay{
   self.projection.recorded_at.get_or_insert_with(Instant::now);
   eprintln!("CP_RECORD waiting for screen");
  }
  Ok(())
 }
 async fn negotiate_features(&mut self,offered:&[catplay_carplay::msg::ControllerFeature])->Vec<catplay_carplay::msg::ControllerFeature>{
  let geometry=self.geometry();
  let enabled=self.projection.negotiate(geometry,&config::options_for(Some(geometry)),offered,self.is_airplay);
  eprintln!("CP_FEATURES offered={offered:?} enabled={enabled:?}");
  enabled
 }
 async fn open_iap2(&mut self)->Option<catplay_iap2_client::CsmSessionBox>{
  if self.is_airplay{return None;}
  Some(Box::new(gps_iap2::GpsIap2Session::new(self.mfi.clone(),config::bluetooth_name(),self.gps.clone(),self.socket.clone())))
 }
 async fn on_command_raw(&mut self,command:&catplay_carplay::msg::Command)->RtspResult<catplay_carplay::rtsp_frame::RtspResponse>{
  if !self.is_airplay {
   if let catplay_carplay::msg::Command::ModesChanged(update)=command {
    // A partial update for Siri or navigation says nothing about phone use.
    use catplay_carplay::modes::{AppStateEnum,EntityEnum};
    let modes=update.0.app_states.iter().filter(|app|app.app_state_id==AppStateEnum::PhoneCall);
    if let Some(busy)=modes.map(|mode|mode.entity!=EntityEnum::None).reduce(|a,b|a||b){
     self.gps.call_state.send_modify(|phone|phone.status.in_call_mode=Some(busy));
    }
   }
   if let catplay_carplay::msg::Command::RequestUI(request)=command {
    if request.url.as_deref()!=Some("videoplayback:") {
     let control=std::os::unix::net::UnixDatagram::unbound().map_err(|_|RtspError::Closed)?;
     control.send_to(&[1],format!("{}.control",self.socket)).map_err(|_|RtspError::Closed)?;
     log::info!("CAR_RETURN_REQUESTED");
    }
   }
  }
  Ok(catplay_carplay::rtsp_frame::RtspResponse::new(None,catplay_carplay::rtsp_frame::HttpStatus::Ok))
 }
 async fn on_info(&mut self,info:&mut InfoMessageResponse){
  let geometry=self.geometry();
  let options=config::options_for(Some(geometry));
  let (w,h)=(geometry.width,geometry.height);
  configure_audio(info,options.pcm_music && !self.is_airplay,options.pcm_calls && !self.is_airplay,if self.is_airplay{None}else{media_output_latency()});
  if self.is_airplay {
   let name=format!("{} AirPlay",config::bluetooth_name());
   info.name=name.clone();
   info.model="AppleTV3,2".into();
   info.manufacturer="Apple Inc.".into();
   info.displays=vec![Display{
    width:Some(w.into()),
    height:Some(h.into()),
    width_pixels:w.into(),
    height_pixels:h.into(),
    width_physical:0,
    height_physical:0,
    refresh_rate:Some(60),
    max_fps:Some(30),
    overscanned:Some(false),
    rotation:Some(false),
    features:catplay_carplay::msg::DisplayFeature::from_bits_retain(14),
    uuid:"E5F7A68D-7B0F-4305-984B-974F677A150B".into(),
    ..Default::default()
   }];
   eprintln!("AIRPLAY_INFO name={name:?} display={w}x{h} fps=30");
   return;
  }
  info.manufacturer="Tarmac".into();info.model="Tarmac".into();
  info.right_hand_drive=(options.sidebar==config::BarPosition::Right).into();
  self.projection.lighting.advertised(configure_night_mode(info,&options.theme,&self.socket));
  if let Some(mac)=car_bluetooth_mac(&self.socket) {
   if !info.bluetooth_ids.iter().any(|existing|existing.eq_ignore_ascii_case(&mac)) {
    info.bluetooth_ids.push(mac);
   }
   eprintln!("CP_BT_IDS count={}",info.bluetooth_ids.len());
  }
  configure_oem_icon(info,&options);
  configure_carplay_display(info,&options,geometry,self.projection.view_enabled);
  if info.displays[0].view_areas.is_some(){self.projection.advertised_view(geometry);}
 }
 async fn open_microphone(&mut self,_:catplay_carplay::msg::StreamType,_:catplay_carplay::msg::AudioType,_:catplay_carplay::audio::AudioStreamBasicDescription)->RtspResult<catplay_carplay::audio::AudioRecorderBox<i16>>{
  Ok(Box::new(microphone::Microphone::new(&self.socket)?))
 }
 async fn open_screen(&mut self,_:Duration)->RtspResult<ScreenReceiverSinkBox>{
  let pipe=UnixStream::connect(&self.socket).await.map_err(|e|{
   eprintln!("SCREEN_ERR bridge connection failed errno={}",e.raw_os_error().unwrap_or(0));
   RtspError::Closed
  })?;
  let airplay_control=if self.is_airplay {
   let ctrl=format!("{}.control",self.socket);
   if let Ok(s)=std::os::unix::net::UnixDatagram::unbound(){let _=s.set_nonblocking(true);let _=s.send_to(&[5],&ctrl);}
   eprintln!("AIRPLAY_SCREEN_OPEN");
   Some(ctrl)
  }else{None};
  if !self.is_airplay{eprintln!("CP_SCREEN_OPEN");}
  Ok(Box::new(Screen{first_frame:self.projection.first_frame.clone(),pipe,start:Instant::now(),config:None,last_slow:None,airplay_control,frames:0}))
 }
 async fn open_audio(&mut self,latency:Duration,stream_type:catplay_carplay::msg::StreamType,kind:catplay_carplay::msg::AudioType,codec:catplay_carplay::msg::AudioFormat,format:catplay_carplay::audio::AudioStreamBasicDescription,_:bool)->RtspResult<catplay_carplay::audio::AudioPlayerBox<i16>>{
  use catplay_carplay::msg::{AudioType,StreamType};
  let call=!self.is_airplay && stream_type==StreamType::MainAudio && kind==AudioType::Telephony;
  let socket=std::os::unix::net::UnixDatagram::unbound().map_err(|_|RtspError::Closed)?;
  socket.set_nonblocking(true).map_err(|_|RtspError::Closed)?;
  let media=kind==AudioType::Media && matches!(stream_type,StreamType::MainAudio|StreamType::MainHighAudio);
  // A distinct socket gives older bridges raw PCM without a capability file.
  let timed=!self.is_airplay && media && socket.connect(format!("{}.media",self.socket)).is_ok();
  let mut route=AudioRoute::Standard;
  // Only a bridge with a configured speech sink binds .voice. Never put
  // native speech PCM on the fixed 48 kHz stereo .call queue.
  let voice_output=if call {
   guidance_format(&self.socket).filter(|_|socket.connect(format!("{}.voice",self.socket)).is_ok())
  }else{None};
  let (out_rate,out_channels)=if let Some(output)=voice_output {
   output
  }else if !self.is_airplay && stream_type==StreamType::AltAudio {
   let dedicated=socket.connect(format!("{}.guidance",self.socket)).is_ok();
   route=AudioRoute::Guidance{state:self.call_state.clone(),generation:0,dedicated};
   if dedicated {
    guidance_format(&self.socket).unwrap_or((16000,1))
   }else{
    socket.connect(format!("{}.audio",self.socket)).map_err(|_|RtspError::Closed)?;
    (48000,2)
   }
  }else{
   if timed {
    route=AudioRoute::Media(pcm::Player::new(&socket,latency).map_err(|_|RtspError::Closed)?);
   }else{
    let queue=if call {"call"}else{"audio"};
    socket.connect(format!("{}.{queue}",self.socket)).map_err(|_|RtspError::Closed)?;
   }
   (48000,2)
  };
  let (encoding,codec_id)=audio_encoding(codec);
  let label=if call {"call"} else if stream_type==StreamType::AltAudio {"alternate"} else if kind==AudioType::Media || stream_type==StreamType::MainHighAudio {"music"} else {"main"};
  eprintln!("CP_AUDIO route={label} codec={encoding} hz={} channels={} out_hz={out_rate} out_channels={out_channels} requested_ms={} timed={}",format.sample_rate,format.channels_per_frame,latency.as_millis(),u8::from(timed));
  if stream_type!=StreamType::AltAudio {
   // SETUP opens playback before the recorder. The call queue needs its
   // control message before the first microphone or playback packet.
   let tag=if voice_output.is_some(){0x35}else if call {0x33}else{0x31};
   let mut msg=[tag,codec_id,format.channels_per_frame as u8,0,0,0,0];
   msg[3..].copy_from_slice(&format.sample_rate.to_be_bytes());
   let announce=|| -> std::io::Result<_> {
    let control=std::os::unix::net::UnixDatagram::unbound()?;
    control.connect(format!("{}.control",self.socket))?;
    if call {control.set_write_timeout(Some(Duration::from_millis(100)))?;}
    else {control.set_nonblocking(true)?;}
    control.send(&msg)?;
    Ok(control)
   };
   let state=call.then(||self.call_state.lock().unwrap());
   match announce(){
    Ok(control)=>if let Some(mut state)=state {
     state.generation+=1;
     let sink=if voice_output.is_some(){state.voice_generation+=1;CallSink::Voice}else{CallSink::Media};
     state.sink=Some(sink);
     route=AudioRoute::Call{control,state:self.call_state.clone(),sink};
    },
    Err(e)=>{
     log::warn!("CP_AUDIO_FORMAT {e}");
     if call {return Err(RtspError::Closed);}
    }
   }
  }
  let voice=(call&&format.channels_per_frame==1).then(||voice::Resampler::new(format.sample_rate,out_rate));
  Ok(Box::new(Audio{socket,ring:None,rate:48000,channels:2,out_rate,out_channels,phase:0,previous:[0,0],voice,route,pending:std::collections::VecDeque::new(),pcm_buf:Vec::with_capacity(16384),dropped:0,gaps:0,last_pcm:None}))
 }
}
impl AsyncShutdown for Receiver {}
impl EventSleeper for Receiver {}
impl EventReconciler for Receiver {type Error=RtspError;}
fn firmware_wifi(key:&str)->Option<String>{
 let text=std::fs::read_to_string("/etc/catplay/catplay.conf").ok()?;let mut wifi=false;
 for line in text.lines(){let line=line.trim();if line.starts_with('['){wifi=line=="[wifi_network]";continue;}
  if wifi {if let Some((name,value))=line.split_once('='){if name.trim()==key{return Some(value.trim().trim_matches('"').to_string());}}}
 }None
}
fn main()->Result<(),Box<dyn std::error::Error>>{
 eprintln!("CP_BOOT 1: executable entered");
 if std::env::args().nth(1).as_deref()==Some("--oem-info"){
  use catplay_carplay::rtsp_frame::{HttpStatus,RtspResponse};
  use std::io::Write;
  let mut info=InfoMessageResponse::default();
  let geometry=std::env::var("AA_VIDEO_SOCKET").ok().and_then(|s|display::Geometry::read(&s));
  let options=config::options_for(geometry);
  catplay_carplay::carplay_rx::sink::AirPlayReceiver::setup_audio_defaults(&mut info);
  configure_audio(&mut info,options.pcm_music,options.pcm_calls,media_output_latency());
  configure_oem_icon(&mut info,&options);
  if let Ok(socket)=std::env::var("AA_VIDEO_SOCKET"){
   configure_night_mode(&mut info,&options.theme,&socket);
   if let Some(geometry)=display::Geometry::read(&socket){
    configure_carplay_display(&mut info,&options,geometry,true);
   }
  }
  let mut response=RtspResponse::new(None,HttpStatus::Ok);
  response.set_plist(info)?;
  std::io::stdout().lock().write_all(&response.payload)?;
  return Ok(());
 }
 // Preserve the single-core dongle default; the Pi profile opts into workers.
 let workers=std::env::var("AA_RUNTIME_WORKERS").ok().and_then(|s|s.parse::<usize>().ok()).unwrap_or(1).clamp(1,4);
 let mut builder=if workers==1 {tokio::runtime::Builder::new_current_thread()} else {
  let mut builder=tokio::runtime::Builder::new_multi_thread();builder.worker_threads(workers);builder
 };
 let runtime=builder.enable_all().build()?;
 eprintln!("CP_BOOT 2: runtime ready");
 runtime.block_on(run())
}
fn airplay_iface_mac(iface:&str)->Option<macaddr::MacAddr6>{
 let raw=std::fs::read_to_string(format!("/sys/class/net/{iface}/address")).ok()?;
 let mac:macaddr::MacAddr6=raw.trim().parse().ok()?;
 let mut b=mac.into_array();
 b[0]^=0x02;
 b[5]=b[5].wrapping_add(1);
 Some(macaddr::MacAddr6::from(b))
}
async fn start_airplay_server(
 iface:&str,
 airplay_name:&str,
 homekit:catplay_hap::HomekitStorageRef,
 shared:AirPlayServerShared,
 socket:String,
)->Result<AirPlayServer,String>{
 let mac=airplay_iface_mac(iface).ok_or_else(||format!("{iface} MAC not ready"))?;
 let mut server=AirPlayServer::new(
  7000,
  mac,
  iface,
  homekit,
  None,
  shared,
  AirPlayReceiverProfile::AppleTV,
  move||Receiver{
   call_state:Default::default(),
   projection:display::Projection::default(),
   session:None,
   socket:socket.clone(),
   input_task:None,
   touch_generation:None,
   handle:None,
   session_active:false,
   mfi:None,
   gps:gps_iap2::GpsHub::new(),
   is_airplay:true,
  },
 );
 server.bind().await.map_err(|e|format!("bind :7000 failed: {e}"))?;
 server.start_advertise_named("airplay.local.",airplay_name).map_err(|e|format!("bonjour advertise failed: {e}"))?;
 eprintln!("AIRPLAY_READY port=7000");
 Ok(server)
}
async fn run()->Result<(),Box<dyn std::error::Error>>{
 eprintln!("CP_BOOT 3: initializing logger");
 // The upstream debug and trace loggers dump decoded messages and raw
 // packets, including call identifiers, even for unsolicited updates.
 env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(if std::env::var("AA_DIAGNOSTIC").as_deref()==Ok("1"){"info"}else{"warn"}))
  .filter_module("catplay_iap2_client::tokio::async_client",log::LevelFilter::Error)
  .filter_module("catplay_iap2_link::LinkLayer[client]",log::LevelFilter::Error)
  .init();
 eprintln!("CP_BOOT 4: logger ready");
 let args:Vec<_>=std::env::args().collect();
 if args.get(1).map(String::as_str)==Some("--self-test"){
  // Exercise the same icon transformation and HID encoder used by the radio
  // without reading pairing material, opening Bluetooth or binding a socket.
  let icons=config::projection_icons(include_bytes!("../assets/car.png"));
  if icons.len()!=3 || catplay_hid::TouchScreenSingleReport::new(true,1,1).to_bytes().is_empty(){
   return Err("Receiver self-test failed".into());
  }
  eprintln!("CP_SELF_TEST_OK");
  return Ok(());
 }
 if args.get(1).map(String::as_str)==Some("--tap")&&args.len()==5{
  let x:u16=args[3].parse()?;let y:u16=args[4].parse()?;
  let (w,h)=display_size();if x>=w||y>=h{return Err("Coordinates outside negotiated display".into());}
  let socket=tokio::net::UnixDatagram::unbound()?;socket.connect(&args[2])?;
  socket.send(&catplay_hid::TouchScreenSingleReport::new(true,x,y).to_bytes()).await?;
  tokio::task::yield_now().await;
  socket.send(&catplay_hid::TouchScreenSingleReport::new(false,x,y).to_bytes()).await?;
  return Ok(());
 }
 if args.len()!=4{return Err("Usage: catplay-aa-rx RAM_STATE_DIR WIFI_SSID VIDEO_SOCKET; password in AA_WIFI_PASSWORD".into());}
 let state=std::path::Path::new(&args[1]);
 eprintln!("CP_BOOT 5: loading local MFi identity");
 let mfi=Arc::new(MfiDeviceLocal::new(&std::fs::read(state.join("certificate.p7b"))?,&std::fs::read(state.join("identity.pk8"))?)?);
 eprintln!("CP_BOOT 6: MFi ready");
 // Keep receiver identity and last successful peer across RAM sessions and boots.
 let pairing=std::env::var_os("AA_PAIRING_DIR").map(std::path::PathBuf::from).unwrap_or_else(||"/persist/aa-settings".into());
 match std::fs::create_dir(&pairing){Ok(())=>{},Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(e)=>return Err(e.into())};
 use std::os::unix::fs::PermissionsExt;
 std::fs::set_permissions(&pairing,std::fs::Permissions::from_mode(0o700))?;
 let homekit_path=pairing.join("homekit_rx_db.bin");
 if let Err(e)=std::fs::read(&homekit_path){if e.kind()==std::io::ErrorKind::NotFound{if let Ok(bytes)=std::fs::read(state.join("homekit_rx_db.bin")){std::fs::write(&homekit_path,bytes)?;}}else{return Err(e.into());}}
 let homekit=HomekitStorageFile::file_without_metadata(homekit_path.to_str().ok_or("pairing path")?)?;
 let airplay_homekit_path=pairing.join("homekit_airplay_db.bin");
 let airplay_homekit=HomekitStorageFile::file_without_metadata(airplay_homekit_path.to_str().ok_or("airplay pairing path")?)?;
 let last_peer=pairing.join("last-iphone.txt");
 let password=firmware_wifi("password").or_else(||std::fs::read_to_string("/persist/config.txt").ok().and_then(|text|text.lines().filter_map(|line|line.split_once('=')).filter(|(key,_)|key.trim()=="wifi_password").map(|(_,value)|value.trim().trim_matches('"').to_string()).filter(|value|value.len()>=8&&value.len()<=63).last()).or_else(||std::env::var("AA_WIFI_PASSWORD").ok()));let socket=args[3].clone();
 eprintln!("CP_BOOT 7: starting wireless receiver");
 let mut pairing=bluetooth::Discovery::start(&last_peer).await.map_err(|_|{
  eprintln!("BT_AGENT_FAILED");
  "Bluetooth setup unavailable"
 })?;
 let mut terminate=tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
 let ssid_override=firmware_wifi("ssid").or_else(||std::fs::read_to_string("/persist/config.txt").ok().and_then(|text|text.lines().filter_map(|line|line.split_once('=')).filter(|(key,_)|key.trim()=="wifi_name").map(|(_,value)|value.trim().trim_matches('"').to_string()).filter(|name|!name.is_empty()&&name.len()<=29).map(|base|format!("{base}_AP")).last()));
 let ssid=ssid_override.as_deref().unwrap_or(&args[2]);
 let receiver_name=config::bluetooth_name();
 let airplay_name=format!("{receiver_name} AirPlay");
 let session_mfi:catplay_mfi::MfiDeficeRef=mfi.clone();
 let shared=AirPlayServerShared::new();
 let carplay_socket=socket.clone();
 let health=maintenance::Health::new(&socket)?;
 let layouts=display::LayoutHistory::default();
 let channel=std::env::var("AA_WIFI_CHANNEL").ok().and_then(|v|v.parse::<u8>().ok()).filter(|c|*c>0);
 let mut receiver=CarPlayWirelessGadget::new(homekit,Some(mfi),shared.clone(),&receiver_name,"hci0","wlan0",ssid,password.as_deref(),password.is_some(),channel,Some(last_peer.to_str().ok_or("peer cache path")?),move||Receiver{call_state:Default::default(),projection:layouts.attempt(),session:None,socket:carplay_socket.clone(),input_task:None,touch_generation:None,handle:None,session_active:false,mfi:Some(session_mfi.clone()),gps:gps_iap2::GpsHub::new(),is_airplay:false});
 let mut airplay_server:Option<AirPlayServer>=None;
 let mut airplay_retry_at=Instant::now();
 log::info!("Standalone CarPlay + AirPlay receiver starting; no car-side CarPlay dependency");
 let mut discovery_retry=None;
 let mut led=status_led::StatusLed::new(std::path::Path::new("/run/tarmac"),std::path::Path::new(&socket),config::dir());
 let result=loop {
  if airplay_server.is_none()&&Instant::now()>=airplay_retry_at {
   match start_airplay_server("wlan0",&airplay_name,airplay_homekit.clone(),shared.clone(),socket.clone()).await {
    Ok(srv)=>{airplay_server=Some(srv);}
    Err(err)=>{
     log::debug!("AIRPLAY_START_DEFERRED: {err}");
     airplay_retry_at=Instant::now()+Duration::from_secs(2);
    }
   }
  }
  let paused=std::path::Path::new(maintenance::MAINTENANCE).try_exists().unwrap_or(true);
  let display=maintenance::display_ready(&socket);
  receiver.child_mut().set_invites_blocked(paused || !display);
  let _=receiver.reconcile().await;
  let active=ACTIVE_CARPLAY_SESSIONS.load(std::sync::atomic::Ordering::SeqCst)>0;
  let setup=bluetooth::Setup::for_state(receiver.child().bluetooth_ready(),paused,active,display);
  if !active || discovery_retry.is_none_or(|due| Instant::now()>=due) {
   discovery_retry=None;
   if pairing.update(setup).await.is_err() {
    eprintln!("BT_DISCOVERY_FAILED");
    // A BlueZ restart must not terminate an established Wi-Fi projection.
    // Supervise can restore the registrations when the session ends.
    if !active {break Err("Bluetooth discovery unavailable".into());}
    discovery_retry=Some(Instant::now()+Duration::from_secs(2));
   }
  }
  if let Some(led)=led.as_mut(){
   let waiting=discovery_retry.is_none() && setup!=bluetooth::Setup::Hidden && !receiver.child().bluetooth_connected();
   led.update(Instant::now(),waiting);
  }
  if let Err(e)=health.update(receiver.state().as_ref().ok(),airplay_server.is_some()){
   break Err(e.into());
  }
  tokio::select!{
   _=tokio::signal::ctrl_c()=>break Ok(()),
   _=terminate.recv()=>break Ok(()),
   _=receiver.sleep()=>{},
   _=tokio::time::sleep(Duration::from_millis(100))=>{}
  }
 };
 pairing.stop().await;
 if let Some(mut srv)=airplay_server.take(){srv.shutdown().await;}
 receiver.shutdown().await;
 result
}
#[cfg(test)]mod lifecycle_tests{
 use super::*;
 #[tokio::test]
 async fn phone_mode_is_preserved_across_unrelated_updates(){
  use catplay_carplay::modes::{AppStateChanged,AppStateEnum,EntityEnum,ModesChanged};
  use catplay_carplay::msg::{Command,CommandModesChanged};
  let mut receiver=Receiver{call_state:Default::default(),projection:display::Projection::default(),session:None,socket:String::new(),
   input_task:None,touch_generation:None,handle:None,session_active:false,mfi:None,gps:gps_iap2::GpsHub::new(),is_airplay:false};
  let status=receiver.gps.call_state.subscribe();
  assert_eq!(status.borrow().status.in_call_mode,None);
  for (app_state_id,entity,expected) in [
   (AppStateEnum::PhoneCall,EntityEnum::None,false),
   (AppStateEnum::PhoneCall,EntityEnum::Controller,true),
   (AppStateEnum::Speech,EntityEnum::None,true),
   (AppStateEnum::PhoneCall,EntityEnum::None,false),
  ]{
   let command=Command::ModesChanged(CommandModesChanged(ModesChanged{
    app_states:vec![AppStateChanged{app_state_id,entity,speech_mode:None}],..Default::default()
   }));
   receiver.on_command_raw(&command).await.unwrap();
   assert_eq!(status.borrow().status.in_call_mode,Some(expected));
  }
 }
 #[test]fn old_receiver_cannot_remove_new_touch_socket(){
  let base=format!("/tmp/cp-touch-test-{}",std::process::id());let path=format!("{base}.touch");let control_path=format!("{base}.control");
  let control=std::os::unix::net::UnixDatagram::bind(&control_path).unwrap();control.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
  let _socket=std::os::unix::net::UnixDatagram::bind(&path).unwrap();
  TOUCH_GENERATION.store(42,std::sync::atomic::Ordering::SeqCst);
  let old=Receiver{call_state:Default::default(),projection:display::Projection::default(),session:None,socket:base.clone(),input_task:None,touch_generation:Some(41),handle:None,session_active:false,mfi:None,gps:gps_iap2::GpsHub::new(),is_airplay:false};
  let new=Receiver{call_state:Default::default(),projection:display::Projection::default(),session:None,socket:base.clone(),input_task:None,touch_generation:Some(42),handle:None,session_active:false,mfi:None,gps:gps_iap2::GpsHub::new(),is_airplay:false};
  drop(old);assert!(std::os::unix::net::UnixDatagram::bind(&path).is_err());
  drop(new);let mut event=[0u8;1];control.recv(&mut event).unwrap();assert_eq!(event,[4]);
  let _replacement=std::os::unix::net::UnixDatagram::bind(&path).unwrap();let _=std::fs::remove_file(path);let _=std::fs::remove_file(control_path);
 }
 #[test]fn effective_night_mode_respects_manual_and_auto(){
  assert_eq!(effective_night_mode("auto",Some(true)),Some(true));
  assert_eq!(effective_night_mode("auto",Some(false)),Some(false));
  assert_eq!(effective_night_mode("auto",None),None);
  assert_eq!(effective_night_mode("night",Some(false)),Some(true));
  assert_eq!(effective_night_mode("day",Some(true)),Some(false));
 }
}

#[cfg(test)]
mod audio_gap_tests {
 use super::*;
 use catplay_carplay::audio::{AudioPlayer,AudioPlayerEvent,RingBuffer};

 // Seed the same queue as a WouldBlock send. Filling a different socket
 // can exhaust its own send buffer before the receiver's queue is full.
 fn blocked_prompt(receiver:&Receiver,dedicated:bool)->Audio {
  let socket=std::os::unix::net::UnixDatagram::unbound().unwrap();
  let (suffix,out_rate,out_channels)=if dedicated {("guidance",16000,1)}else{("audio",48000,2)};
  socket.connect(format!("{}.{suffix}",receiver.socket)).unwrap();
  socket.set_nonblocking(true).unwrap();
  let route=AudioRoute::Guidance{state:receiver.call_state.clone(),generation:0,dedicated};
  let mut prompt=Audio{socket,ring:None,rate:48000,channels:2,out_rate,out_channels,phase:0,
   previous:[0,0],voice:None,route,pending:Default::default(),pcm_buf:Vec::new(),dropped:0,gaps:0,last_pcm:None};
  prompt.on_event(AudioPlayerEvent::AddedDataToRing); // observe the current generation
  prompt.enqueue(&789i16.to_le_bytes().repeat(out_rate as usize*out_channels/100));
  prompt
 }

 #[tokio::test]
 async fn rapid_volume_steps_have_distinct_hid_presses() {
  let mut key=MediaKey::default();
  let mut sent=Vec::new();
  for state in [7,7,7,0,8,8] {key.report(state,|button|sent.push(button));}
  assert_eq!(sent,[7,0,7,0,7,0,8,0,8]);
  tokio::time::timeout(Duration::from_secs(1),key.wait_for_release()).await.unwrap();
  key.report(0,|button|sent.push(button));
  assert_eq!(sent.last(),Some(&0));
  assert!(key.release.is_none());
  key.report(3,|_|{});
  key.report(3,|button|assert_eq!(button,3)); // a held play/pause remains held
 }

 #[tokio::test]
 async fn only_call_playback_selects_the_short_buffer_and_direct_mic() {
  use catplay_carplay::{audio::AudioStreamBasicDescription,msg::{AudioFormat,AudioType,StreamType}};
  let base=format!("/tmp/cp-audio-test-{}",std::process::id());
  let control=std::os::unix::net::UnixDatagram::bind(format!("{base}.control")).unwrap();
  let peer=std::os::unix::net::UnixDatagram::bind(format!("{base}.audio")).unwrap();
  let calls=std::os::unix::net::UnixDatagram::bind(format!("{base}.call")).unwrap();
  for s in [&control,&peer,&calls]{s.set_nonblocking(true).unwrap();}
  let mut receiver=Receiver{call_state:Default::default(),projection:display::Projection::default(),session:None,socket:base.clone(),
   input_task:None,touch_generation:None,handle:None,session_active:false,mfi:None,gps:gps_iap2::GpsHub::new(),is_airplay:false};
  // Without a dedicated guidance sink, AltAudio shares the media queue.
  // A prompt during a call must not be waiting there after hangup.
  let stereo=AudioStreamBasicDescription::fill_pcm(48000,16,16,2,false);
  let mut prompt=receiver.open_audio(Duration::ZERO,StreamType::AltAudio,AudioType::Default,AudioFormat::PCM_48000_STEREO,stereo,false).await.unwrap();
  let (mut nav,ring)=RingBuffer::<i16>::spsc(8192);
  prompt.init(ring,stereo).unwrap();
  for (kind,codec,tag,id) in [
   (AudioType::Telephony,AudioFormat::OPUS_24000_MONO,0x33,3),
   (AudioType::Telephony,AudioFormat::PCM_24000_MONO,0x33,1),
   (AudioType::SpeechRecognition,AudioFormat::OPUS_24000_MONO,0x31,3),
  ] {
   let format=AudioStreamBasicDescription::fill_pcm(24000,16,16,1,false);
   let mut blocked=(tag==0x33).then(||blocked_prompt(&receiver,false));
   let mut audio=receiver.open_audio(Duration::from_millis(60),StreamType::MainAudio,kind,codec,format,true).await.unwrap();
   let mut report=[0;8];
   assert_eq!(control.recv(&mut report).unwrap(),7);
   assert_eq!(&report[..7],&[tag,id,1,0,0,0x5d,0xc0]);
   let (mut input,ring)=RingBuffer::<i16>::spsc(8192);
   audio.init(ring,format).unwrap();
   input.write(&[1234;480]);
   audio.on_event(AudioPlayerEvent::AddedDataToRing);
   let mut bytes=[0;8192];
   let (active,idle)=if tag==0x33 {(&calls,&peer)} else {(&peer,&calls)};
   assert_eq!(active.recv(&mut bytes).unwrap(),3840);
   assert!(bytes[384..3840].chunks_exact(2).all(|s|s==1234i16.to_le_bytes()));
   if tag==0x33 && id==3 {
    nav.write(&[321;960]);
    prompt.on_event(AudioPlayerEvent::AddedDataToRing);
   }
   assert_eq!(idle.recv(&mut bytes).unwrap_err().kind(),ErrorKind::WouldBlock);
   drop(audio);
   if tag==0x33 {
    // No callback between setup and hangup. Drop any queued shared prompt.
    blocked.as_mut().unwrap().on_event(AudioPlayerEvent::AddedDataToRing);
    assert_eq!(peer.recv(&mut bytes).unwrap_err().kind(),ErrorKind::WouldBlock);
    assert_eq!(control.recv(&mut report).unwrap(),1);
    assert_eq!(report[0],0x34);
    nav.write(&[456;960]);
    prompt.on_event(AudioPlayerEvent::AddedDataToRing);
    assert_eq!(peer.recv(&mut bytes).unwrap(),1920);
    assert!(bytes[..1920].chunks_exact(2).all(|s|s==456i16.to_le_bytes()));
   }
   assert_eq!(control.recv(&mut report).unwrap_err().kind(),ErrorKind::WouldBlock);
  }
  for suffix in ["audio","call","control"]{std::fs::remove_file(format!("{base}.{suffix}")).unwrap();}
 }

 #[tokio::test]
 async fn voice_volume_requires_a_ready_sink_and_reserves_it_only_for_the_call() {
  use catplay_carplay::{audio::AudioStreamBasicDescription as Pcm,msg::{AudioFormat,AudioType,StreamType}};
  use std::os::unix::net::UnixDatagram;
  let dir=std::env::temp_dir().join(format!("cp-voice-{}",std::process::id()));
  std::fs::create_dir(&dir).unwrap();
  let base=dir.join("video").display().to_string();
  let bind=|name:&str|{
   let socket=UnixDatagram::bind(format!("{base}.{name}")).unwrap();
   socket.set_nonblocking(true).unwrap();
   socket
  };
  let control=bind("control");
  let media=bind("call");
  let prompts=bind("guidance");
  let fmt=format!("{base}.guidance.fmt");
  std::fs::write(&fmt,"16000 1\n").unwrap();
  let mut receiver=Receiver{call_state:Default::default(),projection:display::Projection::default(),session:None,socket:base.clone(),
   input_task:None,touch_generation:None,handle:None,session_active:false,mfi:None,gps:gps_iap2::GpsHub::new(),is_airplay:false};
  let stereo=Pcm::fill_pcm(48000,16,16,2,false);
  let mut prompt=receiver.open_audio(Duration::ZERO,StreamType::AltAudio,AudioType::Default,AudioFormat::PCM_48000_STEREO,stereo,false).await.unwrap();
  let (mut nav,ring)=RingBuffer::<i16>::spsc(8192);
  prompt.init(ring,stereo).unwrap();
  let mut voice=None;
  for (advertised,ready,codec,id,tag,frames,channels) in [
   ("16000 1",false,AudioFormat::OPUS_24000_MONO,3,0x33,960,2), // older bridge
   ("bad 16000 1",true,AudioFormat::OPUS_24000_MONO,3,0x33,960,2),
   ("16000 1",true,AudioFormat::OPUS_24000_MONO,3,0x35,320,1),
   ("48000 2",true,AudioFormat::PCM_24000_MONO,1,0x35,960,2),
  ] {
   if ready && voice.is_none(){voice=Some(bind("voice"));}
   std::fs::write(&fmt,advertised).unwrap();
   // Leave a blocked prompt in the receiver. Only calls taking the
   // dedicated sink should invalidate it, even without a prompt callback.
   let mut blocked=blocked_prompt(&receiver,true);
   let mono=Pcm::fill_pcm(24000,16,16,1,false);
   let mut call=receiver.open_audio(Duration::from_millis(60),StreamType::MainAudio,AudioType::Telephony,codec,mono,true).await.unwrap();
   let mut buf=[0;8192];
   assert_eq!(control.recv(&mut buf).unwrap(),7);
   assert_eq!(&buf[..7],&[tag,id,1,0,0,0x5d,0xc0]);
   let (mut input,ring)=RingBuffer::<i16>::spsc(8192);
   call.init(ring,mono).unwrap();
   input.write(&[1234;480]);
   call.on_event(AudioPlayerEvent::AddedDataToRing);
   let peer=if tag==0x35 {voice.as_ref().unwrap()} else {&media};
   let n=peer.recv(&mut buf).unwrap();
   let header=if tag==0x35 {
    let stamp=u64::from_be_bytes(buf[..8].try_into().unwrap());
    assert!(stamp>0 && stamp<=pcm::now_us());
    8
   }else{0};
   assert_eq!(n,header+frames*channels*2);
   assert!(buf[header+96*channels*2..n].chunks_exact(2).all(|s|s==1234i16.to_le_bytes()));
   assert!(media.recv(&mut buf).is_err() && voice.as_ref().is_none_or(|v|v.recv(&mut buf).is_err()));
   nav.write(&[123;960]);
   prompt.on_event(AudioPlayerEvent::AddedDataToRing);
   if tag==0x35 {assert_eq!(prompts.recv(&mut buf).unwrap_err().kind(),ErrorKind::WouldBlock);}
   else {assert_eq!(prompts.recv(&mut buf).unwrap(),320);}
   drop(call);
   blocked.on_event(AudioPlayerEvent::AddedDataToRing);
   if tag==0x35 {assert_eq!(prompts.recv(&mut buf).unwrap_err().kind(),ErrorKind::WouldBlock);}
   else {
    assert_eq!(prompts.recv(&mut buf).unwrap(),320);
    assert!(buf[..320].chunks_exact(2).all(|s|s==789i16.to_le_bytes()));
   }
   assert_eq!(control.recv(&mut buf).unwrap(),1);
   assert_eq!(buf[0],0x34);
   nav.write(&[456;960]);
   prompt.on_event(AudioPlayerEvent::AddedDataToRing);
   assert_eq!(prompts.recv(&mut buf).unwrap(),320);
   assert!(buf[..320].chunks_exact(2).all(|s|s==456i16.to_le_bytes()));
  }
  std::fs::remove_dir_all(dir).unwrap();
 }

 #[tokio::test]
 async fn only_carplay_media_uses_the_playout_clock() {
  use catplay_carplay::{audio::AudioStreamBasicDescription as Pcm,msg::{AudioFormat,AudioType,StreamType}};
  use tokio::net::UnixDatagram;
  let base=format!("/tmp/cp-media-test-{}",std::process::id());
  let raw=UnixDatagram::bind(format!("{base}.audio")).unwrap();
  let mut rx=Receiver{call_state:Default::default(),projection:display::Projection::default(),session:None,socket:base.clone(),
   input_task:None,touch_generation:None,handle:None,session_active:false,mfi:None,gps:gps_iap2::GpsHub::new(),is_airplay:false};
  let stereo=Pcm::fill_pcm(48000,16,16,2,false);
  let mono=Pcm::fill_pcm(16000,16,16,1,false);
  let calls=UnixDatagram::bind(format!("{base}.call")).unwrap();
  let _control=UnixDatagram::bind(format!("{base}.control")).unwrap();
  let mut media=None;
  for (stream,kind,codec,format,airplay,timed) in [
   (StreamType::MainAudio,AudioType::Media,AudioFormat::PCM_48000_STEREO,stereo,false,false),
   (StreamType::MainAudio,AudioType::Media,AudioFormat::PCM_48000_STEREO,stereo,false,true),
   (StreamType::MainHighAudio,AudioType::Media,AudioFormat::AAC_LC_48000_STEREO,stereo,false,true),
   (StreamType::MainAudio,AudioType::Telephony,AudioFormat::PCM_16000_MONO,mono,false,false),
   (StreamType::MainAudio,AudioType::SpeechRecognition,AudioFormat::PCM_16000_MONO,mono,false,false),
   (StreamType::AltAudio,AudioType::Default,AudioFormat::PCM_48000_STEREO,stereo,false,false),
   (StreamType::GeneralAudio,AudioType::Media,AudioFormat::PCM_48000_STEREO,stereo,true,false),
  ] {
   rx.is_airplay=airplay;
   let mut sink=rx.open_audio(Duration::from_millis(32),stream,kind,codec,format,false).await.unwrap();
   let (mut input,ring)=RingBuffer::<i16>::spsc(1024);
   sink.init(ring,format).unwrap();
   input.write(&[1,2,3,4]);
   sink.on_event(AudioPlayerEvent::AddedDataToRing);
   let mut packet=[0;256];
   let peer=if timed{media.as_ref().unwrap()}else if kind==AudioType::Telephony{&calls}else{&raw};
   let receive=||async {
    let mut b=[0;256];
    let n=tokio::time::timeout(Duration::from_secs(1),peer.recv(&mut b)).await.unwrap().unwrap();
    b[..n].to_vec()
   };
   let first=receive().await;
   if timed {
    assert_eq!((first[0],first.len()),(0,13));
    assert!(peer.try_recv(&mut packet).is_err());
    sink.on_event(AudioPlayerEvent::Start);
    let data=receive().await;
    assert_eq!(data[0],1);
    assert_eq!(data[1..13],first[1..13]);
    assert_eq!(data[13..],[1,0,2,0,3,0,4,0]);
    sink.on_event(AudioPlayerEvent::Stop);
    assert_eq!(receive().await[0],2);
   }else{
    assert_eq!(first.len()%4,0);
   }
   if media.is_none(){media=Some(UnixDatagram::bind(format!("{base}.media")).unwrap());}
  }
  std::fs::remove_file(format!("{base}.call")).unwrap();
  std::fs::remove_file(format!("{base}.control")).unwrap();
  std::fs::remove_file(format!("{base}.audio")).unwrap();
  std::fs::remove_file(format!("{base}.media")).unwrap();
 }

 #[test]
 fn blocked_small_pcm_packets_survive_preroll_and_stay_bounded() {
  let (socket,_peer)=std::os::unix::net::UnixDatagram::pair().unwrap();
  let mut audio=Audio{socket,ring:None,rate:48000,channels:2,out_rate:48000,out_channels:2,phase:0,
   previous:[0,0],voice:None,route:AudioRoute::Standard,pending:Default::default(),pcm_buf:Vec::new(),dropped:0,gaps:0,last_pcm:None};
  let mut expected=Vec::new();
  // 62 packets of 352 stereo frames span 455 ms.
  for n in 0..62 {
   let packet=[n;352*4];
   audio.enqueue(&packet);
   expected.extend_from_slice(&packet);
  }
  assert_eq!(audio.dropped,0);
  assert_eq!(audio.pending.iter().flatten().copied().collect::<Vec<_>>(),expected);
  for _ in 0..200 {audio.enqueue(&[42;352*4]);}
  assert!(audio.dropped>0 && audio.pending.len()==16);
  assert!(audio.pending.iter().all(|b|b.len()<=PCM_PACKET_BYTES && b.len()%4==0));
 }

 #[tokio::test]
 async fn long_rtp_hole_restarts_at_the_first_real_sample_in_one_callback() {
  // Cover both a gap that fits in the ring and one split across an
  // overflow and the ring's gap bitmap. No later callback may be needed.
  for (capacity,frames) in [(262144,352),(131072,1024)] {
   let (socket,peer)=std::os::unix::net::UnixDatagram::pair().unwrap();
   socket.set_nonblocking(true).unwrap();
   peer.set_nonblocking(true).unwrap();
   let peer=tokio::net::UnixDatagram::from_std(peer).unwrap();
   let (mut input,ring)=RingBuffer::<i16>::spsc(capacity);
   let route=AudioRoute::Media(pcm::Player::new(&socket,Duration::from_millis(250)).unwrap());
   let mut audio=Audio{socket,ring:Some(ring),rate:48000,channels:2,out_rate:48000,out_channels:2,phase:0,
    previous:[0,0],voice:None,route,pending:Default::default(),pcm_buf:Vec::new(),dropped:0,gaps:0,last_pcm:None};
   input.write(&[1;1920]);
   audio.on_event(AudioPlayerEvent::AddedDataToRing);
   input.advance_timeline(2*48000*2);
   input.write(&vec![2;frames*2]);
   audio.on_event(AudioPlayerEvent::AddedDataToRing);
   assert_eq!(audio.ring.as_mut().unwrap().stat().readable,0);
   audio.on_event(AudioPlayerEvent::Start);
   let mut buf=[0;4096];
   tokio::time::timeout(Duration::from_secs(1),async {
    assert_eq!(peer.recv(&mut buf).await.unwrap(),13);
    assert_eq!(buf[0],0);
    let n=peer.recv(&mut buf).await.unwrap();
    assert_eq!(n,13+4*frames.min(960));
    assert_eq!(buf[0],1);
    assert!(buf[13..n].chunks_exact(2).all(|v|v==[2,0]));
   }).await.unwrap();
  }
 }

 #[tokio::test]
 async fn resampling_preserves_the_full_duration_of_a_capped_hole() {
  let (socket,peer)=std::os::unix::net::UnixDatagram::pair().unwrap();
  socket.set_nonblocking(true).unwrap();
  peer.set_nonblocking(true).unwrap();
  let peer=tokio::net::UnixDatagram::from_std(peer).unwrap();
  let (mut input,ring)=RingBuffer::<i16>::spsc(16384);
  let route=AudioRoute::Media(pcm::Player::new(&socket,Duration::from_millis(100)).unwrap());
  let mut audio=Audio{socket,ring:Some(ring),rate:44100,channels:2,out_rate:48000,out_channels:2,phase:0,
   previous:[0,0],voice:None,route,pending:Default::default(),pcm_buf:Vec::new(),dropped:0,gaps:0,last_pcm:None};
  input.write(&[1;882]);
  audio.on_event(AudioPlayerEvent::AddedDataToRing);
  input.advance_timeline(8820);
  input.write(&[2;882]);
  audio.on_event(AudioPlayerEvent::AddedDataToRing);
  audio.on_event(AudioPlayerEvent::Start);
  let mut buf=[0;4096];
  tokio::time::timeout(Duration::from_secs(2),async {
   assert_eq!(peer.recv(&mut buf).await.unwrap(),13);
   let first=u64::from_be_bytes(buf[5..13].try_into().unwrap());
   // Emit only 50 ms of silence, but timestamp the next real block
   // at 110 ms, after all 100 ms of missing input.
   for (offset,frames) in [(0,480),(10,960),(30,960),(50,480),(110,480)] {
    let n=peer.recv(&mut buf).await.unwrap();
    assert_eq!(n,13+4*frames);
    assert_eq!(u64::from_be_bytes(buf[5..13].try_into().unwrap()),first+offset*1000);
    assert_eq!(buf[13..n].iter().all(|&b|b==0),offset>0&&offset<110);
   }
  }).await.unwrap();
 }

 #[test]
 fn stereo_pcm_preserves_every_sample_across_datagram_boundaries() {
  let (socket,peer)=std::os::unix::net::UnixDatagram::pair().unwrap();
  peer.set_nonblocking(true).unwrap();
  let (mut input,ring)=RingBuffer::<i16>::spsc(16384);
  let mut audio=Audio{socket,ring:Some(ring),rate:48000,channels:2,out_rate:48000,out_channels:2,phase:0,
   previous:[0,0],voice:None,route:AudioRoute::Standard,pending:Default::default(),pcm_buf:Vec::new(),dropped:0,gaps:0,last_pcm:None};
  let samples:Vec<_>=(i16::MIN..=i16::MAX).collect();
  for block in samples.chunks(6144) {
   input.write(block);
   audio.on_event(AudioPlayerEvent::AddedDataToRing);
   let mut received=Vec::new();
   let mut bytes=[0;8192];
   while let Ok(n)=peer.recv(&mut bytes){received.extend_from_slice(&bytes[..n]);}
   assert_eq!(received,block.iter().flat_map(|s|s.to_le_bytes()).collect::<Vec<_>>());
  }
  assert_eq!((audio.dropped,audio.gaps),(0,0));
 }

 #[test]
 fn forwards_silence_for_missing_input_frames() {
  let (socket,peer)=std::os::unix::net::UnixDatagram::pair().unwrap();
  peer.set_nonblocking(true).unwrap();
  let (mut input,ring)=RingBuffer::<i16>::spsc(8192);
  let mut audio=Audio{socket,ring:Some(ring),rate:48000,channels:2,out_rate:48000,out_channels:2,phase:0,
   previous:[0,0],voice:None,route:AudioRoute::Standard,pending:Default::default(),pcm_buf:Vec::new(),dropped:0,gaps:0,last_pcm:None};
  input.advance_timeline(960);
  input.write(&[123,456]);
  audio.on_event(AudioPlayerEvent::AddedDataToRing);
  let mut bytes=[0u8;4096];
  let count=peer.recv(&mut bytes).unwrap();
  assert_eq!(count,1924);
  assert!(bytes[..1920].iter().all(|&byte|byte==0));
  assert_eq!(&bytes[1920..count],&[123,0,200,1]);
 }

 #[test]
 fn decimates_48k_stereo_to_16k_mono_for_guidance() {
  let (socket,peer)=std::os::unix::net::UnixDatagram::pair().unwrap();
  peer.set_nonblocking(true).unwrap();
  let (mut input,ring)=RingBuffer::<i16>::spsc(8192);
  let mut audio=Audio{socket,ring:Some(ring),rate:48000,channels:2,out_rate:16000,out_channels:1,phase:0,
   previous:[0,0],voice:None,route:AudioRoute::Standard,pending:Default::default(),pcm_buf:Vec::new(),dropped:0,gaps:0,last_pcm:None};
  input.write(&[600,600,600,600,600,600,-300,-300,-300,-300,-300,-300]);
  audio.on_event(AudioPlayerEvent::AddedDataToRing);
  let mut bytes=[0u8;64];
  let count=peer.recv(&mut bytes).unwrap();
  assert_eq!(count,4);
  assert_eq!(i16::from_le_bytes([bytes[0],bytes[1]]),600);
  assert_eq!(i16::from_le_bytes([bytes[2],bytes[3]]),-300);
 }

 #[test]
 fn validates_bluetooth_mac_addresses() {
  assert_eq!(parse_bluetooth_mac("02:1a:2b:3c:4d:5e\n").as_deref(),Some("02:1A:2B:3C:4D:5E"));
  assert!(parse_bluetooth_mac("02:1A:2B:3C:4D").is_none());
  assert!(parse_bluetooth_mac("ZZ:1A:2B:3C:4D:5E").is_none());
 }
}
