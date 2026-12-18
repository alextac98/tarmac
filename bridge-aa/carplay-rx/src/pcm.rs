//! One playout timeline for CarPlay media. The decoder never waits for USB.
//! All times sent to aa-phone are Linux CLOCK_MONOTONIC microseconds.
use catplay_carplay::audio::AudioPlayerEvent;
use std::{
    collections::VecDeque,
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};
use tokio::{net::UnixDatagram, sync::Notify, task::JoinHandle};

const HEADER: usize = 13;
const PREPARE: u8 = 0;
const DATA: u8 = 1;
const STOP: u8 = 2;
const IDLE_US: u64 = 2_000_000;
const MAX_LATE_US: u64 = 80_000;
const BLOCK_FRAMES: usize = 960; // 20 ms at the fixed 48 kHz stereo output
const MAX_BLOCKS: usize = 512;

fn now_us() -> u64 {
    let mut ts = std::mem::MaybeUninit::uninit();
    // SAFETY: clock_gettime initializes the timespec on success. Instant
    // does not expose an epoch that can be sent to the other process.
    assert_eq!(
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, ts.as_mut_ptr()) },
        0
    );
    let ts = unsafe { ts.assume_init() };
    ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1_000
}

pub fn output_frame(input_frames: u64, rate: u32) -> u64 {
    input_frames * 48_000 / u64::from(rate)
}

fn duration_us(frames: u64) -> u64 {
    frames * 1_000_000 / 48_000
}

fn header(kind: u8, stream: u32, time: u64) -> [u8; HEADER] {
    let mut packet = [0; HEADER];
    packet[0] = kind;
    packet[1..5].copy_from_slice(&stream.to_be_bytes());
    packet[5..].copy_from_slice(&time.to_be_bytes());
    packet
}

struct Block {
    frame: u64,
    packet: Vec<u8>,
}

impl Block {
    fn frames(&self) -> u64 {
        ((self.packet.len() - HEADER) / 4) as u64
    }
}

struct Clock {
    frame: u64,
    due: u64,
    last_frame: u64,
    last_arrival: u64,
    jitter: u64,
    window: u64,
    earliest: i64,
    correction: i64,
    late_since: Option<u64>,
}

impl Clock {
    fn new(frame: u64, now: u64, latency: u64) -> Self {
        Self {
            frame,
            due: now + latency,
            last_frame: frame,
            last_arrival: now,
            jitter: 0,
            window: now,
            earliest: i64::MAX,
            correction: 0,
            late_since: None,
        }
    }
    fn at(&self, frame: u64) -> u64 {
        self.due + duration_us(frame - self.frame)
    }
    fn observe(&mut self, frame: u64, now: u64, latency: u64) -> bool {
        let dt = now - self.last_arrival;
        let expected = duration_us(frame - self.last_frame);
        // A late burst raises the reserve quickly. Let it decay by 10 ms/s.
        self.jitter = self
            .jitter
            .saturating_sub(expected / 100)
            .max(dt.saturating_sub(expected).min(160_000));
        self.last_arrival = now;
        self.last_frame = frame;
        // A transient outage is followed by a catch-up burst. If *new*
        // samples keep arriving already expired at the normal rate, the
        // source actually stopped advancing. Avoid muting until teardown.
        if now > self.at(frame) + MAX_LATE_US {
            return now - *self.late_since.get_or_insert(now) >= 100_000;
        }
        self.late_since = None;
        // Use the earliest arrival in each five-second window so a delayed
        // packet cannot reset the clock. Limit corrections to 250 ppm.
        let error = (now + latency) as i64 - self.at(frame) as i64;
        self.earliest = self.earliest.min(error);
        if now - self.window >= 5_000_000 {
            self.correction = self.earliest;
            self.window = now;
            self.earliest = i64::MAX;
        }
        let limit = (expected / 4000) as i64;
        let step = self.correction.clamp(-limit, limit);
        self.due = self.due.saturating_add_signed(step);
        self.correction -= step;
        false
    }
}

#[derive(Debug, PartialEq)]
enum Action {
    Wait,
    Sleep(u64),
    Prepare,
    Play(u64),
}

struct Queue {
    latency: u64,
    clock: Option<Clock>,
    blocks: VecDeque<Block>,
    frames: u64,
    prepare: bool,
    started: bool,
    paused: Option<u64>,
    playing: bool,
    dropped: u64,
}

impl Queue {
    fn new(latency: Duration) -> Self {
        Self {
            latency: latency.as_micros().clamp(32_000, 2_000_000) as u64,
            clock: None,
            blocks: VecDeque::new(),
            frames: 0,
            prepare: false,
            started: false,
            paused: None,
            playing: false,
            dropped: 0,
        }
    }
    fn pop(&mut self, lost: bool) {
        self.frames -= self.blocks.pop_front().unwrap().frames();
        if lost {
            self.dropped += 1;
            if self.dropped.is_power_of_two() {
                eprintln!(
                    "CP_AUDIO_DROP blocks={} queued_ms={}",
                    self.dropped,
                    self.frames / 48
                );
            }
        }
    }
    fn push(&mut self, mut frame: u64, pcm: &[u8], now: u64) {
        if pcm.is_empty() {
            return;
        }
        let discontinuity = match &mut self.clock {
            None => true,
            Some(c) if frame < c.last_frame => true,
            Some(_) if self.paused.is_some() => false,
            Some(c) => {
                now - c.last_arrival >= IDLE_US
                    || duration_us(frame - c.last_frame) >= IDLE_US
                    || c.observe(frame, now, self.latency)
            }
        };
        if discontinuity {
            if self.clock.is_some() {
                eprintln!("CP_AUDIO_REBUFFER queued_ms={}", self.frames / 48);
            }
            self.blocks.clear();
            self.frames = 0;
            self.clock = Some(Clock::new(frame, self.paused.unwrap_or(now), self.latency));
            self.prepare = true;
            self.playing = false;
        }
        for chunk in pcm.chunks(BLOCK_FRAMES * 4) {
            let mut packet = Vec::with_capacity(HEADER + chunk.len());
            packet.resize(HEADER, 0);
            packet.extend_from_slice(chunk);
            self.blocks.push_back(Block { frame, packet });
            let count = (chunk.len() / 4) as u64;
            frame += count;
            self.frames += count;
            // Limit both sample storage and metadata for tiny packets.
            while duration_us(self.frames) > self.latency + 500_000
                || self.blocks.len() > MAX_BLOCKS
            {
                self.pop(true);
            }
        }
    }
    fn event(&mut self, event: AudioPlayerEvent, now: u64) {
        match event {
            AudioPlayerEvent::Pause => {
                self.paused.get_or_insert(now);
            }
            AudioPlayerEvent::Start => {
                if let Some(paused) = self.paused.take()
                    && let Some(clock) = &mut self.clock
                {
                    clock.due += now - paused;
                    clock.last_arrival = now;
                    clock.window = now;
                    clock.earliest = i64::MAX;
                    clock.late_since = None;
                    self.prepare = true;
                    self.playing = false;
                }
                self.started = true;
                eprintln!(
                    "CP_AUDIO_START requested_ms={} queued_ms={}",
                    self.latency / 1000,
                    self.frames / 48
                );
            }
            _ => {}
        }
    }
    fn action(&mut self, now: u64) -> Action {
        if self.paused.is_some() {
            return Action::Wait;
        }
        if self.prepare {
            return Action::Prepare;
        }
        if !self.started {
            return Action::Wait;
        }
        while let Some(block) = self.blocks.front() {
            let clock = self.clock.as_ref().unwrap();
            let due = clock.at(block.frame);
            // Never slide the whole stream to replay a backlog after a
            // genuine outage. Keep recoverable late packets in order.
            if now >= due + MAX_LATE_US {
                self.pop(true);
                continue;
            }
            let wake = if !self.playing {
                // Start is a gate, not another latency period. Guard an
                // unexpectedly shallow queue, but allow short clips to drain.
                let target = (60_000 + clock.jitter).min(self.latency);
                if duration_us(self.frames) < target {
                    due + 40_000
                } else {
                    due
                }
            } else {
                // Vary how much of the reserve is delivered to AA, never
                // the presentation time. One short burst primes the radio.
                let lead = (40_000 + clock.jitter).min(120_000).min(self.latency);
                due.saturating_sub(lead)
            };
            return if wake > now {
                Action::Sleep(wake - now)
            } else {
                Action::Play(due)
            };
        }
        Action::Wait
    }
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Notify,
    stream: u32,
}

pub struct Player {
    state: Arc<Shared>,
    task: JoinHandle<()>,
}

impl Player {
    pub fn new(socket: &std::os::unix::net::UnixDatagram, latency: Duration) -> io::Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        let socket = UnixDatagram::from_std(socket.try_clone()?)?;
        let state = Arc::new(Shared {
            queue: Mutex::new(Queue::new(latency)),
            wake: Notify::new(),
            stream: NEXT.fetch_add(1, Ordering::Relaxed),
        });
        let task = tokio::spawn(pump(state.clone(), socket));
        Ok(Self { state, task })
    }
    pub fn push(&self, frame: u64, pcm: &[u8]) {
        self.state.queue.lock().unwrap().push(frame, pcm, now_us());
        self.state.wake.notify_one();
    }
    pub fn event(&self, event: AudioPlayerEvent) {
        self.state.queue.lock().unwrap().event(event, now_us());
        self.state.wake.notify_one();
    }
    pub fn stop(&self, socket: &std::os::unix::net::UnixDatagram) {
        self.task.abort();
        let mut q = self.state.queue.lock().unwrap();
        q.blocks.clear();
        q.frames = 0;
        q.prepare = false;
        let _ = socket.send(&header(STOP, self.state.stream, 0));
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn pump(state: Arc<Shared>, socket: UnixDatagram) {
    loop {
        let action = state.queue.lock().unwrap().action(now_us());
        match action {
            Action::Wait => state.wake.notified().await,
            Action::Sleep(us) => tokio::select! {
                _ = state.wake.notified() => {},
                _ = tokio::time::sleep(Duration::from_micros(us)) => {},
            },
            Action::Prepare | Action::Play(_) => {
                // Recheck after backpressure, including pause and expiration.
                // Only a nonblocking syscall runs under the queue lock.
                if socket.writable().await.is_err() {
                    break;
                }
                let mut q = state.queue.lock().unwrap();
                let result = match q.action(now_us()) {
                    Action::Prepare => {
                        let due = q.clock.as_ref().unwrap().due;
                        socket
                            .try_send(&header(PREPARE, state.stream, due))
                            .map(|_| q.prepare = false)
                    }
                    Action::Play(due) => {
                        let block = q.blocks.front_mut().unwrap();
                        block.packet[..HEADER].copy_from_slice(&header(DATA, state.stream, due));
                        socket.try_send(&block.packet).map(|_| {
                            if !q.playing {
                                eprintln!(
                                    "CP_AUDIO_PLAYOUT queued_ms={} jitter_ms={}",
                                    q.frames / 48,
                                    q.clock.as_ref().unwrap().jitter / 1000
                                );
                                q.playing = true;
                            }
                            q.pop(false);
                        })
                    }
                    _ => continue,
                };
                if let Err(e) = result
                    && e.kind() != io::ErrorKind::WouldBlock
                {
                    log::warn!("AUDIO_PCM write failed: {e}");
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const PCM: [u8; BLOCK_FRAMES * 4] = [1; BLOCK_FRAMES * 4];
    const FRAME: u64 = BLOCK_FRAMES as u64;

    #[test]
    fn pause_freezes_queued_audio_and_resume_preserves_spacing() {
        let mut q = Queue::new(Duration::from_millis(250));
        q.push(0, &[1; 3 * BLOCK_FRAMES * 4], 0);
        q.prepare = false;
        q.event(AudioPlayerEvent::Start, 250_000);
        q.event(AudioPlayerEvent::Pause, 250_000);
        assert_eq!(q.action(3_250_000), Action::Wait);
        q.event(AudioPlayerEvent::Start, 3_250_000);
        assert_eq!(q.action(3_250_000), Action::Prepare);
        q.prepare = false;
        assert_eq!(q.action(3_250_000), Action::Play(3_250_000));
        q.pop(false);
        q.playing = true;
        assert_eq!(q.action(3_250_000), Action::Play(3_270_000));
        assert_eq!(q.dropped, 0);
    }

    #[test]
    fn start_requires_permission_and_counts_playable_frames() {
        let mut q = Queue::new(Duration::from_millis(250));
        q.push(0, &PCM, 0);
        assert_eq!(q.action(0), Action::Prepare);
        q.prepare = false;
        assert_eq!(q.action(250_000), Action::Wait);
        q.event(AudioPlayerEvent::Start, 250_000);
        assert_eq!(q.action(250_000), Action::Sleep(40_000));
        // A 100 ms RTP hole is not 100 ms of playable audio.
        q.push(6 * FRAME, &PCM, 250_000);
        assert_eq!(q.frames, 2 * FRAME);
        assert_eq!(q.action(250_000), Action::Sleep(40_000));
        // A short clip with no further packets still drains.
        assert_eq!(q.action(290_000), Action::Play(250_000));
        q.pop(false);
        q.playing = true;
        assert_eq!(q.action(290_000), Action::Play(370_000));
    }

    // Submit a source running at 20 ms/packet, stall, then deliver every
    // delayed packet. Both queue and playout are driven by simulated time.
    fn trace(latency: u64, stall_at: u64, stall: u64) -> (Vec<(u64, u64)>, u64) {
        let mut q = Queue::new(Duration::from_millis(latency));
        let mut input = 0;
        let mut out = Vec::new();
        for ms in 0..=2000 {
            let now = ms * 1000;
            if !(stall_at..stall_at + stall).contains(&ms) {
                while input < 70 && input * 20 <= ms {
                    q.push(input * FRAME, &PCM, now);
                    input += 1;
                }
            }
            if ms == latency {
                q.event(AudioPlayerEvent::Start, now);
            }
            loop {
                match q.action(now) {
                    Action::Prepare => q.prepare = false,
                    Action::Play(due) => {
                        out.push((q.blocks[0].frame / FRAME, due));
                        assert!(due <= now + 120_000);
                        assert!(now <= due + MAX_LATE_US);
                        q.playing = true;
                        q.pop(false);
                    }
                    _ => break,
                }
            }
        }
        (out, q.dropped)
    }

    #[test]
    fn early_and_mid_song_stalls_within_reserve_lose_no_samples() {
        for stall_at in [60, 700] {
            for latency in [250, 450] {
                let (out, dropped) = trace(latency, stall_at, 180);
                assert_eq!(dropped, 0);
                assert_eq!(
                    out,
                    (0..70)
                        .map(|i| (i, latency * 1000 + i * 20_000))
                        .collect::<Vec<_>>()
                );
            }
        }
    }

    #[test]
    fn long_outage_does_not_move_later_samples() {
        for (latency, stall) in [(450, 600), (60, 180)] {
            let (out, dropped) = trace(latency, 700, stall);
            assert!(dropped > 0);
            assert_eq!(out.len() as u64 + dropped, 70);
            assert_eq!(out.last().unwrap().0, 69);
            for (i, ts) in out {
                assert_eq!(ts, latency * 1000 + i * 20_000);
            }
        }
    }

    #[test]
    fn bounded_memory_tiny_packets_and_real_stream_breaks() {
        let mut q = Queue::new(Duration::from_millis(250));
        for n in 0..1000 {
            q.push(n, &[0; 4], duration_us(n));
        }
        assert_eq!(q.blocks.len(), MAX_BLOCKS);
        for n in 1..=50 {
            q.push(1000 + n * FRAME, &PCM, 20_000 + n * 20_000);
        }
        assert!(q.frames <= 750 * 48);
        q.push(0, &PCM, 4_000_000);
        assert_eq!(q.frames, FRAME);
        assert_eq!(q.action(4_000_000), Action::Prepare);
        // Source stops advancing and resumes without a catch-up burst.
        for i in 1..=7 {
            q.push(i * FRAME, &PCM, 4_600_000 + i * 20_000);
        }
        assert_eq!(q.clock.as_ref().unwrap().frame, 6 * FRAME);
        assert!(q.prepare);
    }

    #[test]
    fn drift_is_slewed_and_jitter_decays() {
        let mut clock = Clock::new(0, 0, 250_000);
        for i in 1..=1000 {
            let before = clock.due;
            let arrival = i * 20_002 + if i == 25 { 10_000 } else { 0 };
            assert!(!clock.observe(i * FRAME, arrival, 250_000));
            assert!(clock.due.abs_diff(before) <= 5);
            if i == 25 {
                assert!(clock.jitter >= 10_000);
            }
        }
        assert!(clock.jitter < 100);
        assert!(clock.due > 250_000 && clock.due <= 252_000);
        assert_eq!(output_frame(44100, 44100), 48000);
        assert_eq!(output_frame(147, 44100), 160);
    }

    #[tokio::test]
    async fn blocked_socket_wakes_without_another_decoder_callback() {
        let (tx, rx) = std::os::unix::net::UnixDatagram::pair().unwrap();
        tx.set_nonblocking(true).unwrap();
        rx.set_nonblocking(true).unwrap();
        let mut queued = 0;
        while tx.send(&PCM).is_ok() {
            queued += 1;
        }
        let player = Player::new(&tx, Duration::from_millis(100)).unwrap();
        player.push(0, &[1; 3 * BLOCK_FRAMES * 4]);
        player.event(AudioPlayerEvent::Start);
        tokio::task::yield_now().await;
        let mut buf = [0; HEADER + BLOCK_FRAMES * 4];
        for _ in 0..queued {
            assert_eq!(rx.recv(&mut buf).unwrap(), PCM.len());
        }
        let rx = UnixDatagram::from_std(rx).unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            assert_eq!(rx.recv(&mut buf).await.unwrap(), HEADER);
            assert_eq!(buf[0], PREPARE);
            let first = u64::from_be_bytes(buf[5..HEADER].try_into().unwrap());
            for i in 0..3 {
                assert_eq!(rx.recv(&mut buf).await.unwrap(), buf.len());
                assert_eq!(buf[0], DATA);
                assert_eq!(
                    u64::from_be_bytes(buf[5..HEADER].try_into().unwrap()),
                    first + i * 20_000
                );
                assert_eq!(&buf[HEADER..], &PCM);
            }
        })
        .await
        .unwrap();
        player.stop(&tx);
    }
}
