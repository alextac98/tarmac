#define main phone_program_main
#include "../src/aa_phone.c"
#undef main
#include <assert.h>
/* Fake head unit: every message the sender emits is captured instead of going through TLS. */
static int out_n,out_ch[64],out_id[64];static size_t out_len[64];static unsigned char out_body[64][16];
static int pcm_peer;static unsigned char pcm[3840];
static void capture(int ch,int id,const void *data,size_t n){
 if(ch==audio_channel&&id==0)assert(n==sizeof pcm+8&&!memcmp((const unsigned char*)data+8,pcm,sizeof pcm));
 assert(out_n<64);out_ch[out_n]=ch;out_id[out_n]=id;out_len[out_n]=n;memcpy(out_body[out_n],data,n<16?n:16);out_n++;
}
static void play(int blocks){for(int i=0;i<blocks;i++)assert(send(pcm_peer,pcm,sizeof pcm,0)==(ssize_t)sizeof pcm);}
static void speech_packet(int peer,uint64_t now){
 unsigned char packet[8+sizeof pcm];
 for(int i=7;i>=0;i--){packet[i]=(unsigned char)now;now>>=8;}
 memcpy(packet+8,pcm,sizeof pcm);
 assert(send(peer,packet,sizeof packet,0)==sizeof packet);
}
static int media_peer;
static void media_packet(unsigned kind,unsigned stream,uint64_t due){
 unsigned char packet[MEDIA_HEADER+sizeof pcm]={0};
 packet[0]=kind;packet[4]=stream;
 for(int i=12;i>=5;i--){packet[i]=(unsigned char)due;due>>=8;}
 size_t n=MEDIA_HEADER;
 if(kind==MEDIA_DATA){memcpy(packet+MEDIA_HEADER,pcm,sizeof pcm);n+=sizeof pcm;}
 assert(send(media_peer,packet,n,0)==(ssize_t)n);
}
static uint64_t timestamp(int index){
 assert(out_ch[index]==audio_channel&&out_id[index]==0);
 uint64_t result=0;
 for(int i=0;i<8;i++)result=(result<<8)|out_body[index][i];
 return result;
}
int main(void){
 send_hook=capture;audio_channel=4;
 int pair[2];assert(!socketpair(AF_UNIX,SOCK_DGRAM,0,pair));audio_fd=pair[0];pcm_peer=pair[1];
 int calls[2];assert(!socketpair(AF_UNIX,SOCK_DGRAM,0,calls));call_fd=calls[0];
 for(size_t i=0;i<sizeof pcm;i+=2){pcm[i]=0x10;pcm[i+1]=0x27;} /* level 10000 */
 pcm[0]=0xf0;pcm[1]=0xd8; /* opposite polarity in first left sample */
 const uint64_t start=0,t=10000000;
 /* Uconnect VP2 media sink CONFIG from the car: HEADUNIT, max_unacked 4096, index 0. */
 unsigned char uconnect[]={0x08,0x02,0x10,0x80,0x20,0x18,0x00};
 audio_on_config((unsigned char[]){8,2,16,4,24,1},6);
 assert(!audio_ready);
 audio_on_config(uconnect,sizeof uconnect);
 assert(audio_ready&&audio_max_unacked==4096&&out_n==0); /* no START before audio focus */
 /* CarPlay PCM without focus: request GAIN once, stream nothing. */
 play(1);audio_pump(t,start);
 assert(out_n==1&&out_ch[0]==0&&out_id[0]==0x12&&out_len[0]==2&&out_body[0][1]==1&&audio_discarded==1&&!audio_streaming);
 play(1);audio_pump(t+100000,start);
 assert(out_n==1&&audio_discarded==2); /* request pending: no repeat */
 /* GAIN -> START session 1, configuration 0, then timestamped PCM. */
 audio_preroll_us=60000;audio_on_focus(1);play(1);audio_pump(t+140000,start);
 assert(out_n==1&&!audio_streaming);
 audio_pump(t+199999,start);assert(out_n==1);
 audio_pump(t+200000,start);audio_preroll_us=0;
 assert(out_n==3&&out_ch[1]==4&&out_id[1]==0x8001&&out_len[1]==4&&!memcmp(out_body[1],"\x08\x01\x10\x00",4));
 assert(out_ch[2]==4&&out_id[2]==0&&out_len[2]==sizeof pcm+8&&audio_streaming&&audio_sent==1&&audio_peak==10000);
 /* The announced window lets blocks flow ahead of acknowledgements. */
 play(5);audio_pump(t+300000,start);assert(audio_sent==6&&audio_unacked==6);
 uint64_t stamp=0;
 for(int i=0;i<8;i++)stamp=(stamp<<8)|out_body[3][i];
 assert(stamp==t+300000); /* a delayed burst starts at current session time */
 unsigned char ack[]={0x08,0x01,0x10,0x01};audio_on_ack(ack,sizeof ack);assert(audio_unacked==5&&audio_acks==1);
 /* Quiet iPhone: STOP after 2 s, focus kept for a quick restart. */
 audio_pump(t+300000+AUDIO_STOP_IDLE_US+1,start);
 assert(out_id[out_n-1]==0x8002&&out_len[out_n-1]==0&&!audio_streaming&&audio_focus==2);
 /* Next song: new session id. */
 int before=out_n;play(1);audio_pump(t+3000000,start);
 assert(out_n==before+2&&out_id[before]==0x8001&&out_body[before][1]==2&&out_id[before+1]==0);
 /* Focus loss while playing: STOP + HID Pause + hold off re-request during cooldown. */
 char bridge[64];
 snprintf(bridge,sizeof bridge,"/tmp/audio-flow-%ld",(long)getpid());
 assert(setenv("AA_VIDEO_SOCKET",bridge,1)==0);
 struct sockaddr_un touch_addr={.sun_family=AF_UNIX};
 snprintf(touch_addr.sun_path,sizeof touch_addr.sun_path,"%s.touch",bridge);
 int touch_rx=socket(AF_UNIX,SOCK_DGRAM,0);
 assert(touch_rx>=0&&bind(touch_rx,(struct sockaddr*)&touch_addr,sizeof touch_addr)==0);
 audio_on_focus_at(3,t+3000000);assert(out_id[out_n-1]==0x8002&&!audio_streaming&&!audio_focus&&audio_paused_by_focus);
 unsigned char hid[2];
 assert(recv(touch_rx,hid,sizeof hid,MSG_DONTWAIT)==2&&hid[0]==0x20&&hid[1]==2); /* Pause */
 before=out_n;unsigned dropped=audio_discarded;play(1);audio_pump(t+3100000,start);
 assert(out_n==before&&audio_discarded==dropped+1); /* trailing PCM discarded without stealing focus */
 /* Unsolicited focus GAIN (2nd click of Uconnect Pause/Mute): send HID Play once and resume. */
 audio_on_focus_at(1,t+3200000);
 assert(audio_focus==2&&!audio_paused_by_focus);
 assert(recv(touch_rx,hid,sizeof hid,MSG_DONTWAIT)==2&&hid[0]==0x20&&hid[1]==1); /* Play */
 audio_on_focus_at(1,t+3250000);
 assert(recv(touch_rx,hid,sizeof hid,MSG_DONTWAIT)==-1&&errno==EAGAIN); /* no duplicate Play */
 /* Start streaming again, lose focus, then wait past cooldown to test manual resume request. */
 play(1);audio_pump(t+3300000,start);assert(audio_streaming);
 audio_on_focus_at(3,t+3400000);assert(!audio_streaming&&audio_paused_by_focus);
 assert(recv(touch_rx,hid,sizeof hid,MSG_DONTWAIT)==2&&hid[0]==0x20&&hid[1]==2); /* Pause */
 before=out_n;dropped=audio_discarded;
 play(1);audio_pump(t+3400000+AUDIO_FOCUS_RETRY_US+1,start);
 assert(out_n==before+1&&out_id[before]==0x12&&out_body[before][1]==1&&audio_discarded==dropped+1&&!audio_paused_by_focus);
 /* Silence for 15 s: focus released. */
 audio_on_focus(1);
 assert(recv(touch_rx,hid,sizeof hid,MSG_DONTWAIT)==-1&&errno==EAGAIN); /* requested gain must not send Play */
 audio_pump(t+30000000,start);
 assert(out_id[out_n-1]==0x12&&out_body[out_n-1][1]==4&&!audio_focus&&!audio_last);
 assert(audio_window(0)==1&&audio_window(100000)==AUDIO_WINDOW_MAX);
 assert(parse_audio_preroll(NULL)==0&&parse_audio_preroll("")==0&&parse_audio_preroll("0")==0);
 assert(parse_audio_preroll("1")==60000&&parse_audio_preroll("60")==60000&&parse_audio_preroll("80")==80000);
 assert(parse_audio_preroll("5")==10000&&parse_audio_preroll("999")==600000&&parse_audio_preroll("bad")==0);
 /* A call takes over even during the Pi's music startup wait. */
 audio_preroll_us=450000;
 uint64_t now=t+32000000;
 audio_on_focus_at(1,now);play(1);audio_pump(now,start);
 assert(audio_prime_until==now+450000);
 audio_on_focus_at(3,now);
 const unsigned char call[]={0x33,3,1,0,0,0x5d,0xc0},music[]={0x31,2,2,0,0,0xbb,0x80};
 source_format(call);assert(audio_call&&source_codec==3&&source_hz==24000);
 audio_pump(now,start);assert(!audio_prime_until); /* no stale music */
 before=out_n;dropped=audio_discarded;
 assert(send(calls[1],pcm,sizeof pcm,0)==sizeof pcm);
 audio_pump(now,start);
 assert(audio_prime_until==now+40000&&audio_focus==1&&audio_discarded==dropped);
 assert(out_n==before+1&&out_id[before]==0x12&&out_body[before][1]==1);
 audio_on_focus_at(1,now+20000);
 audio_pump(now+39999,start);assert(!audio_streaming);
 audio_pump(now+40000,start);assert(audio_streaming&&audio_discarded==dropped);
 audio_on_focus_at(3,now+50000);assert(!audio_streaming&&!audio_paused_by_focus);
 source_format(music);assert(!audio_call&&playback_preroll()==450000);
 /* With the radio's ACK window full, the next media block remains
  * queued. It must not be sent as the first block of a call. */
 audio_preroll_us=0;audio_max_unacked=1;
 audio_on_focus_at(1,now+60000);play(2);audio_pump(now+60000,start);
 assert(audio_streaming&&audio_unacked==1);
 source_format(call);assert(!playback_preroll());
 audio_pump(now+61000,start);assert(!audio_streaming);
 /* Media can already be queued when we process call TEARDOWN. Keep
  * that media, and discard any remaining speech under backpressure. */
 assert(send(calls[1],pcm,sizeof pcm,0)==sizeof pcm);
 audio_pump(now+62000,start);assert(audio_streaming&&audio_unacked==1);
 unsigned char stale_ack[]={8,(unsigned char)(audio_session-1),16,1};
 audio_on_ack(stale_ack,sizeof stale_ack);assert(audio_unacked==1);
 unsigned char current_ack[]={8,(unsigned char)audio_session,16,1};
 audio_on_ack(current_ack,sizeof current_ack);assert(!audio_unacked);
 assert(send(calls[1],pcm,sizeof pcm,0)==sizeof pcm);
 audio_pump(now+62500,start);assert(audio_unacked==1);
 assert(send(calls[1],pcm,sizeof pcm,0)==sizeof pcm);
 play(1);playback_role(0);
 assert(!audio_call&&!audio_streaming&&!source_codec);
 before=out_n;audio_pump(now+63000,start);
 assert(out_n==before+2&&audio_streaming&&out_id[before]==0x8001);
 /* Pre-roll transition with the first speech already queued. */
 audio_stop("test");audio_preroll_us=450000;play(1);audio_pump(now+64000,start);
 assert(audio_prime_until==now+514000);
 assert(send(calls[1],pcm,sizeof pcm,0)==sizeof pcm);
 source_format(call);audio_pump(now+65000,start);
 assert(audio_prime_until==now+105000);
 audio_pump(now+105000,start);assert(audio_streaming);
 assert(recv(call_fd,hid,sizeof hid,MSG_DONTWAIT)==-1&&errno==EAGAIN);
 /* The receiver can die after a screen-only disconnect. */
 live_disconnected=1;check_live_audio(now+106000);live_disconnected=0;
 assert(audio_call&&audio_streaming);
 close(touch_rx); /* A crashed receiver leaves a stale pathname. */
 check_live_audio(now+107000);assert(audio_call);
 check_live_audio(now+1106000);assert(!audio_call&&!audio_streaming&&!audio_prime_until);
 unlink(touch_addr.sun_path);
 /* If we hang up during the first pre-roll there is no consumed PCM to
  * start the idle timer. A grant must still be released. */
 for(int granted=0;granted<=1;granted++){
  now+=20000000;audio_pump(now,start);assert(!audio_last&&!audio_focus);
  source_format(call);
  if(granted)audio_on_focus_at(1,now);
  assert(send(calls[1],pcm,sizeof pcm,0)==sizeof pcm);
  audio_pump(now,start);assert(audio_focus==1+granted&&audio_prime_until>now);
  if(!granted)audio_on_focus_at(1,now+10000);
  playback_role(0);
  audio_pump(now+AUDIO_RELEASE_IDLE_US+1,start);
  assert(!audio_focus&&out_id[out_n-1]==0x12&&out_body[out_n-1][1]==4);
 }
 /* A real sample allows a focus request during negotiated latency.
  * The legacy 450 ms timer must not run on this stream. */
 int media[2];assert(!socketpair(AF_UNIX,SOCK_DGRAM,0,media));media_fd=media[0];media_peer=media[1];
 const uint64_t boot=now+40000000,origin=boot-7000000;
 audio_preroll_us=450000;audio_max_unacked=1;out_n=0;
 media_packet(MEDIA_PREPARE,1,boot+250000);audio_pump(boot,origin);
 assert(out_n==1&&out_id[0]==0x12&&audio_focus==1&&!audio_streaming);
 media_packet(MEDIA_DATA,1,boot+250000);audio_pump(boot+250000,origin);
 assert(out_n==1&&!audio_prime_until&&media_clock.wait_until==boot+330000);
 audio_on_focus_at(1,boot+260000);audio_pump(boot+260000,origin);
 assert(out_n==3&&out_id[1]==0x8001&&timestamp(2)==7250000);
 /* AA backpressure only changes delivery time. An expired block after
  * a long outage cannot shift the rest of the presentation timeline. */
 dropped=audio_discarded;
 media_packet(MEDIA_DATA,1,boot+270000);audio_pump(boot+270000,origin);
 assert(out_n==3);
 audio_on_ack((unsigned char[]){16,1},2);audio_pump(boot+300000,origin);
 assert(out_n==4&&timestamp(3)==7270000);
 audio_on_ack((unsigned char[]){16,1},2);
 media_packet(MEDIA_DATA,1,boot+290000);media_packet(MEDIA_DATA,1,boot+890000);
 audio_pump(boot+890000,origin);
 assert(out_n==5&&timestamp(4)==7890000&&audio_discarded==dropped+1);
 audio_on_ack((unsigned char[]){16,1},2);
 /* Unrelated or invalid datagrams, including truncated headers, never
  * escape into speaker samples or terminate the active session. */
 media_packet(MEDIA_STOP,2,0);media_packet(MEDIA_DATA,1,boot+890000);
 media_packet(MEDIA_DATA,1,UINT64_MAX);media_packet(MEDIA_DATA,0,boot+910000);
 assert(send(media_peer,"bad",3,0)==3);
 audio_pump(boot+900000,origin);assert(out_n==5&&audio_streaming);
 media_packet(MEDIA_STOP,1,0);audio_pump(boot+920000,origin);
 assert(out_n==6&&out_id[5]==0x8002&&!audio_streaming&&!media_clock.stream);
 /* A denied request may never replay the stale opening on a later gain. */
 audio_focus=0;
 media_packet(MEDIA_PREPARE,2,boot+3300000);audio_pump(boot+3000000,origin);
 assert(audio_focus==1);
 media_packet(MEDIA_DATA,2,boot+3300000);audio_pump(boot+3300000,origin);
 audio_on_focus_at(3,boot+3310000);audio_on_focus_at(1,boot+3320000);
 audio_pump(boot+3320000,origin);assert(!audio_streaming);
 /* A fresh block on that same CarPlay stream is still eligible. */
 media_packet(MEDIA_DATA,2,boot+3340000);audio_pump(boot+3340000,origin);
 assert(audio_streaming&&timestamp(out_n-1)==10340000);
 audio_on_ack((unsigned char[]){16,1},2);
 audio_on_focus_at(3,boot+3350000);
 before=out_n;
 media_packet(MEDIA_DATA,2,boot+3360000);audio_pump(boot+3360000,origin);
 assert(!audio_streaming&&out_n==before);
 media_packet(MEDIA_DATA,2,boot+5400000);audio_pump(boot+5400000,origin);
 assert(audio_focus==1&&media_clock.wait_until);
 audio_on_focus_at(1,boot+5410000);audio_pump(boot+5410000,origin);
 assert(audio_streaming&&timestamp(out_n-1)==12400000);
 /* Fallback prompts on the raw socket do not kill timed playback. */
 audio_on_ack((unsigned char[]){16,1},2);play(1);audio_pump(boot+5420000,origin);
 assert(timestamp(out_n-1)==12420000);
 audio_on_ack((unsigned char[]){16,1},2);
 media_packet(MEDIA_DATA,2,boot+5420000);media_packet(MEDIA_DATA,2,boot+5440000);
 before=out_n;audio_pump(boot+5440000,origin);
 assert(out_n==before+1&&timestamp(out_n-1)==12440000);
 /* Call setup drains only outgoing music. New media may be prepared
  * before the hangup control packet reaches the bridge. */
 media_packet(MEDIA_DATA,2,boot+5460000);
 source_format(call);assert(!media_clock.stream&&audio_call&&!audio_streaming);
 media_packet(MEDIA_PREPARE,3,boot+5600000);
 media_packet(MEDIA_DATA,3,boot+5600000);
 before=out_n;audio_pump(boot+5550000,origin);assert(out_n==before);
 playback_role(0);audio_pump(boot+5600000,origin);
 assert(media_clock.stream==3&&timestamp(out_n-1)==12600000);
 /* With the one-block window full, more than one batch can go stale
  * before the ACK timeout. The same phone stream must restart the sink. */
 for(int i=1;i<=11;i++)media_packet(MEDIA_DATA,3,boot+5600000+i*20000);
 audio_pump(boot+7600001,origin);
 assert(!audio_streaming&&media_clock.stream==3);
 media_packet(MEDIA_DATA,3,boot+7620000);audio_pump(boot+7620000,origin);
 assert(audio_streaming&&timestamp(out_n-1)==14620000);
 /* A focus change races the end of one stream and the next setup.
  * Drop the queued PCM, preserving only the new stream's identity. */
 media_packet(MEDIA_STOP,3,0);media_packet(MEDIA_PREPARE,4,boot+7700000);
 media_packet(MEDIA_DATA,4,boot+7700000);
 audio_on_focus_at(3,boot+7650000);audio_on_focus_at(1,boot+7680000);
 audio_pump(boot+7700000,origin);
 assert(!audio_streaming&&media_clock.stream==4);
 media_packet(MEDIA_DATA,4,boot+7720000);audio_pump(boot+7720000,origin);
 assert(audio_streaming&&timestamp(out_n-1)==14720000);
 /* Teardown and a new PREPARE during shared guidance cannot stop the
  * prompt or force its next packet to wait a full raw pre-roll. */
 audio_on_ack((unsigned char[]){16,1},2);
 play(1);audio_pump(boot+7740000,origin);
 audio_on_ack((unsigned char[]){16,1},2);before=out_n;
 media_packet(MEDIA_STOP,4,0);audio_pump(boot+7745000,origin);
 assert(audio_streaming&&!media_clock.stream&&out_n==before);
 media_packet(MEDIA_PREPARE,5,boot+7780000);audio_pump(boot+7750000,origin);
 play(1);audio_pump(boot+7760000,origin);
 assert(out_n==before+1&&!audio_prime_until&&timestamp(out_n-1)==14760000);
 audio_on_ack((unsigned char[]){16,1},2);
 media_packet(MEDIA_DATA,5,boot+7780000);audio_pump(boot+7780000,origin);
 assert(timestamp(out_n-1)==14780000&&!media_clock.raw_until);
 /* Music has already primed the radio. A gap between two packets of
  * one prompt must not let future music and STOP interrupt the prompt. */
 audio_on_ack((unsigned char[]){16,1},2);
 media_packet(MEDIA_DATA,5,boot+8040000);audio_pump(boot+7800000,origin);
 audio_on_ack((unsigned char[]){16,1},2);
 play(1);audio_pump(boot+7820000,origin);
 assert(timestamp(out_n-1)==15060000);
 audio_on_ack((unsigned char[]){16,1},2);before=out_n;
 media_packet(MEDIA_DATA,5,boot+8080000);media_packet(MEDIA_STOP,5,0);
 audio_pump(boot+7840000,origin);
 assert(out_n==before&&media_clock.wait_until==boot+7860000);
 play(1);audio_pump(boot+7842000,origin);
 assert(out_n==before+1&&timestamp(out_n-1)==15080000);
 audio_on_ack((unsigned char[]){16,1},2);
 audio_pump(boot+7860000,origin);
 assert(audio_streaming&&!media_clock.stream&&!audio_prime_until);
 stop_live_audio();assert(!media_clock.stream&&!media_clock.wait_until);
 /* Never advertise a speech format the radio declined. */
 guidance_on_config((unsigned char[]){8,2,16,1,24,1},6);
 assert(!guidance_ready&&voice_fd<0);
 assert(accepts_config_zero((unsigned char[]){8,2},2));
 assert(accepts_config_zero((unsigned char[]){8,2,24,1,24,0},6));
 assert(accepts_config_zero((unsigned char[]){8,2,26,2,1,0},6));
 assert(!accepts_config_zero((unsigned char[]){8,2,26,1,1},5));
 assert(!accepts_config_zero((unsigned char[]){8,2,26,1,128},5));
 const unsigned char voice[]={0x35,1,1,0,0,0x5d,0xc0};
 source_format(voice);assert(!audio_call);
 int speech[2];assert(!socketpair(AF_UNIX,SOCK_DGRAM,0,speech));
 voice_fd=speech[0];guidance_channel=5;guidance_ready=1;guidance_max_unacked=2;
 guidance_rate=48000;guidance_channels=2;out_n=0;
 speech_packet(speech[1],now_us());
 source_format(voice);
 assert(audio_call==CALL_VOICE&&out_n==1&&out_id[0]==0x12&&out_body[0][1]==2);
 now=now_us();
 audio_pump(now,start);assert(audio_prime_until==now+40000);
 audio_pump(now+40000,start);
 assert(!audio_streaming&&out_n==1);
 audio_on_focus_at(2,now+50000);
 for(int i=0;i<4;i++)speech_packet(speech[1],now+50000);
 audio_pump(now+50000,start);audio_pump(now+90000,start);
 assert(out_n==4&&out_id[1]==0x8001&&out_ch[1]==5);
 assert(out_ch[2]==5&&out_ch[3]==5&&audio_samples==3840&&audio_unacked==2);
 assert(call_levels.blocks==2&&call_levels.peak==10000&&!call_levels.clipped);
 speech_packet(speech[1],now+90000);
 media_packet(MEDIA_PREPARE,6,now+140000);media_packet(MEDIA_DATA,6,now+140000);
 playback_role(PRIMARY);
 assert(out_n==6&&out_ch[4]==5&&out_id[4]==0x8002&&out_id[5]==0x12&&out_body[5][1]==4);
 assert(recv(voice_fd,hid,sizeof hid,MSG_DONTWAIT)==-1&&errno==EAGAIN);
 audio_pump(now+100000,start);assert(audio_focus==1&&!audio_streaming);
 audio_on_focus_at(3,now+110000); /* delayed reply to speech RELEASE */
 audio_pump(now+120000,start);assert(audio_focus==1&&!audio_streaming);
 audio_on_focus_at(1,now+130000);audio_pump(now+140000,start);
 assert(audio_streaming&&out_ch[out_n-1]==4&&timestamp(out_n-1)==now+140000);
 /* A call can end before its transient grant. Neither kind of late
  * speech reply may launch or discard the opening of the next song. */
 for(unsigned grant=2;grant<=7;grant+=5)for(int release_first=0;release_first<2;release_first++){
  out_n=0;
  source_format(voice);now=now_us();
  playback_role(PRIMARY);
  media_packet(MEDIA_PREPARE,grant,now+40000);media_packet(MEDIA_DATA,grant,now+40000);
  audio_pump(now,start);
  audio_on_focus_at(release_first?3:grant,now+10000);audio_pump(now+10000,start);
  assert(audio_focus==1&&!audio_streaming);
  audio_on_focus_at(release_first?grant:3,now+20000);audio_pump(now+20000,start);
  assert(audio_focus==1&&!audio_streaming);
  audio_on_focus_at(1,now+30000);audio_pump(now+40000,start);
  assert(audio_streaming&&timestamp(out_n-1)==now+40000);
 }
 /* A full GAIN before a fresh media request can be the old speech
  * reply, even if the radio already acknowledged RELEASE. */
 for(int release_first=0;release_first<2;release_first++){
  out_n=0;
  source_format(voice);playback_role(PRIMARY);now=now_us();
  audio_on_focus_at(release_first?3:1,now+10000);
  audio_on_focus_at(release_first?1:3,now+20000);
  assert(!audio_focus&&!voice_release_until);
  media_packet(MEDIA_PREPARE,8,now+50000);media_packet(MEDIA_DATA,8,now+50000);
  audio_pump(now+30000,start);
  assert(audio_focus==1&&out_id[out_n-1]==0x12&&out_body[out_n-1][1]==1);
  audio_on_focus_at(1,now+40000);audio_pump(now+50000,start);
  assert(audio_streaming&&timestamp(out_n-1)==now+50000);
 }
 /* A lost RELEASE reply must not mask a later, unrelated loss. */
 source_format(voice);playback_role(PRIMARY);
 audio_on_focus_at(1,now_us());assert(!audio_focus&&voice_release_until);
 audio_on_focus_at(3,now_us()+1100000);assert(audio_focus_at&&!voice_release_until);
 /* Silence or a denial must lead to media GAIN, not an endless
  * sequence of transient requests. Ignore stale queued speech. */
 for(int denied=0;denied<2;denied++){
  source_format(voice);now=now_us();
  if(denied)audio_on_focus_at(3,now);
  speech_packet(speech[1],now);
  audio_pump(now+510000,start);
  assert(audio_call==CALL_FALLBACK&&audio_focus==1&&out_body[out_n-1][1]==1);
  if(denied)audio_on_focus_at(7,now+520000);
  assert(audio_focus==1);
  audio_on_focus_at(1,now+530000);
  speech_packet(speech[1],now+540000);
  audio_pump(now+550000,start);
  assert(audio_streaming&&out_ch[out_n-1]==4&&call_levels.late==1);
  assert(call_levels.max_wait_ms==550);
  if(!denied)audio_on_focus_at(7,now+560000);
  assert(audio_streaming&&audio_focus==2);
  playback_role(PRIMARY);
 }
 /* The old session's counters stay with speech when the radio changes
  * its grant mid-call. */
 source_format(voice);now=now_us();audio_on_focus_at(2,now);
 speech_packet(speech[1],now);audio_pump(now,start);audio_pump(now+40000,start);
 assert(call_levels.blocks==1&&call_levels.peak==10000);
 audio_on_focus_at(6,now+50000);
 assert(audio_call==CALL_FALLBACK&&!call_levels.blocks&&!call_levels.peak);
 playback_role(PRIMARY);
 close(voice_fd);close(speech[1]);
 close(media_fd);close(media_peer);
 puts("Audio flow: CONFIG window 4096, focus before START, new session per stream, STOP on silence and focus loss, release after 15 s: PASS");
}
