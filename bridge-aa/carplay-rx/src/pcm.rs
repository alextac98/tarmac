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
const MAX_LEAD_US: u64 = 250_000;
const QUEUE_SLACK_US: u64 = 500_000;
const CLOCK_TOLERANCE_US: u64 = 1_000;
const BLOCK_FRAMES: usize = 960; // 20 ms at the fixed 48 kHz stereo output
const MAX_BLOCKS: usize = 512;

pub(super) fn now_us() -> u64 {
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
    next_frame: u64,
    last_arrival: u64,
    jitter: u64,
    window: u64,
    earliest: i64,
    correction: i64,
    late_since: Option<(u64, u64)>,
    prefill: u64,
    early: u8,
}

impl Clock {
    fn new(frame: u64, now: u64, latency: u64) -> Self {
        Self {
            frame,
            due: now + latency,
            last_frame: frame,
            next_frame: frame,
            last_arrival: now,
            jitter: 0,
            window: now,
            earliest: i64::MAX,
            correction: 0,
            late_since: None,
            prefill: 0,
            early: 0,
        }
    }
    fn at(&self, frame: u64) -> u64 {
        self.due + duration_us(frame - self.frame)
    }
    // A burst after a gap can exhaust the queue even if the first packet
    // fit. After an eviction, bring the retained head just inside the
    // radio's send window so subsequent arrivals cannot starve it.
    fn limit_lead(&mut self, frame: u64, latest: u64) {
        let due = self.at(frame);
        if due > latest {
            self.frame = frame;
            self.due = latest;
            self.prefill = self.prefill.saturating_sub(due - latest);
            self.earliest = i64::MAX;
            self.correction = 0;
        }
    }
    fn observe(&mut self, frame: u64, now: u64, latency: u64, startup_full: bool) -> bool {
        let dt = now - self.last_arrival;
        let expected = duration_us(frame - self.last_frame);
        // A late burst raises the reserve quickly. Let it decay by 10 ms/s.
        self.jitter = self
            .jitter
            .saturating_sub(expected / 100)
            .max(dt.saturating_sub(expected).min(160_000));
        self.last_arrival = now;
        self.last_frame = frame;
        // Compare missed deadlines across batches. On-time packets later
        // in the same batch say nothing about the next batch's first one.
        let due = self.at(frame);
        // Keep a guard band before the bridge's 80 ms expiry. Repeated
        // packets arriving just inside that cutoff have no transit margin.
        if now >= due + MAX_LATE_US / 2 {
            self.early = 0;
            let late = now - due;
            let (since, initial) = *self.late_since.get_or_insert((now, late));
            if now - since >= 100_000 {
                // Forget isolated misses and allow a backlog to catch up.
                if now - since <= 500_000 && late + 10_000 >= initial {
                    return true;
                }
                self.late_since = Some((now, late));
            }
            return false;
        }
        // Recovery only needs the negotiated reserve. The opening burst
        // may never repeat.
        if due + 10_000 >= now + latency {
            self.late_since = None;
        }
        // RTP supplies relative sample positions, not the sender's wall
        // clock. A burst before Start may be intentional prefill. Keep
        // the first cue and measure subsequent drift from that lead.
        let lead = due.saturating_sub(now + latency);
        if startup_full && now <= self.due && lead > QUEUE_SLACK_US + CLOCK_TOLERANCE_US {
            // Only an oversized source burst can invalidate the initial
            // lead. Allow the same clock drift as the overlap check.
            self.prefill = 0;
        } else if now <= self.due && lead > 40_000 && self.early == 0 {
            self.prefill = self.prefill.max(lead);
            // Earlier observations used a different lead estimate.
            self.earliest = i64::MAX;
            return false;
        }
        let ahead = lead.saturating_sub(self.prefill);
        if ahead > 40_000 || (self.early == 2 && ahead > 0) {
            self.early = (self.early + 1).min(2);
            if self.early == 2 {
                self.due = self.due.saturating_sub(ahead);
                self.window = now;
                self.earliest = i64::MAX;
                self.correction = 0;
            }
            return false;
        }
        self.early = 0;
        // Use the earliest arrival in each five-second window so a delayed
        // packet cannot reset the clock. Limit corrections to 250 ppm.
        let error = (now + latency + self.prefill) as i64 - due as i64;
        self.earliest = self.earliest.min(error);
        if now - self.window >= 5_000_000 {
            // If a burst was followed by silence, retire the prefill
            // estimate instead of adding that interval to playback.
            if self.earliest > 40_000 && self.prefill > 0 {
                self.prefill = self.prefill.saturating_sub(self.earliest as u64);
                self.correction = 0;
            } else {
                self.correction = self.earliest;
            }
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
    startup_eviction: bool,
    // Do not replay time that has already been committed to the radio.
    committed_until: u64,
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
            startup_eviction: false,
            committed_until: 0,
            dropped: 0,
        }
    }
    fn pop(&mut self, lost: bool) {
        let block = self.blocks.pop_front().unwrap();
        self.frames -= block.frames();
        if !lost {
            self.startup_eviction = false;
            self.committed_until = self
                .clock
                .as_ref()
                .unwrap()
                .at(block.frame + block.frames());
        }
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
        // Count the actual playable frames. A timestamp span can include
        // holes, and PCM and AAC callbacks have different block sizes.
        let budget = self.latency + QUEUE_SLACK_US;
        let latest = now + self.latency.min(MAX_LEAD_US);
        let incoming = (pcm.len() / 4) as u64;
        let startup_full = !self.playing && duration_us(self.frames + incoming) > budget;
        let discontinuity = match &mut self.clock {
            None => true,
            Some(c) if frame < c.last_frame || frame < c.frame => true,
            Some(c) if self.paused.is_some() => {
                c.last_frame = frame;
                false
            }
            Some(c) => {
                // The first block can be sent at its own deadline minus
                // the radio lead, independent of the callback's length.
                let unbufferable = frame > c.next_frame && c.at(frame) > latest + budget;
                now - c.last_arrival >= IDLE_US
                    || duration_us(frame - c.last_frame) >= IDLE_US
                    || unbufferable
                    || c.observe(frame, now, self.latency, startup_full)
            }
        };
        if discontinuity {
            if self.clock.is_some() {
                eprintln!("CP_AUDIO_REBUFFER queued_ms={}", self.frames / 48);
            }
            self.blocks.clear();
            self.frames = 0;
            self.clock = Some(Clock::new(frame, self.paused.unwrap_or(now), self.latency));
            self.committed_until = 0;
            self.prepare = true;
            self.playing = false;
            self.startup_eviction = false;
        }
        self.clock.as_mut().unwrap().next_frame = frame + incoming;
        let mut evicted = false;
        for chunk in pcm.chunks(BLOCK_FRAMES * 4) {
            let mut packet = Vec::with_capacity(HEADER + chunk.len());
            packet.resize(HEADER, 0);
            packet.extend_from_slice(chunk);
            self.blocks.push_back(Block { frame, packet });
            let count = (chunk.len() / 4) as u64;
            frame += count;
            self.frames += count;
            // Limit both sample storage and metadata for tiny packets.
            while duration_us(self.frames) > budget || self.blocks.len() > MAX_BLOCKS {
                evicted = true;
                self.startup_eviction = !self.playing;
                self.pop(true);
            }
        }
        if evicted
            && self.paused.is_none()
            && let Some(head) = self.blocks.front()
        {
            self.clock.as_mut().unwrap().limit_lead(head.frame, latest);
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
                    clock.early = 0;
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
            // Allow rounding and oscillator drift, but skip any overlap
            // caused by correcting a delayed first packet.
            if now >= due + MAX_LATE_US || due + CLOCK_TOLERANCE_US < self.committed_until {
                self.pop(true);
                continue;
            }
            let wake = if !self.playing && !self.startup_eviction {
                // Start is a gate, not another latency period. Guard an
                // unexpectedly shallow queue, but allow short clips to drain.
                let target = (60_000 + clock.jitter).min(self.latency);
                if duration_us(self.frames) < target {
                    due + 40_000
                } else {
                    due
                }
            } else {
                // Once Start permits playback, a full queue must also use
                // the radio's reserve. Waiting for each new head's deadline
                // can otherwise let the next input evict it forever.
                due.saturating_sub(MAX_LEAD_US.min(self.latency))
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
        // TEARDOWN can switch directly to a call. Cancel unsent media,
        // then let the matching STOP follow any samples already in flight.
        q.blocks.clear();
        q.frames = 0;
        q.prepare = false;
        let stop = header(STOP, self.state.stream, 0);
        if let Err(e) = socket.send(&stop)
            && e.kind() == io::ErrorKind::WouldBlock
            && let Ok(tx) = socket.try_clone().and_then(UnixDatagram::from_std)
        {
            tokio::spawn(async move {
                // The bridge also stops an idle sink after two seconds.
                let _ = tokio::time::timeout(Duration::from_micros(IDLE_US), tx.send(&stop)).await;
            });
        }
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
                        let due = q.clock.as_ref().unwrap().due.max(now_us());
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
                        assert!(due <= now + MAX_LEAD_US.min(latency * 1000));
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
    fn initial_prefill_keeps_the_opening_and_the_negotiated_start() {
        for (latency, burst, spacing_us, frames) in [
            (250, 4, 0, FRAME), // First 60 ms arrive together.
            (250, 11, 0, FRAME),
            (250, 13, 1000, FRAME),
            (450, 13, 1000, FRAME),
            (250, 25, 1000, FRAME),
            (250, 67, 50, 352), // Small PCM packets just below the queue limit.
            (250, 69, 50, 352),
            (250, 51, 50, 480),
        ] {
            let mut q = Queue::new(Duration::from_millis(latency));
            let mut input = 0;
            let mut played = 0;
            for ms in 0..=7000 {
                let now = ms * 1000;
                while input < 300 {
                    let fast = input.min(burst - 1);
                    let at = fast * spacing_us + duration_us((input - fast) * frames);
                    if at > now {
                        break;
                    }
                    q.push(input * frames, &PCM[..frames as usize * 4], at);
                    input += 1;
                }
                if ms == latency {
                    q.event(AudioPlayerEvent::Start, now);
                }
                loop {
                    match q.action(now) {
                        Action::Prepare => q.prepare = false,
                        Action::Play(due) => {
                            assert_eq!(q.blocks[0].frame, played * frames);
                            assert!(
                                due.abs_diff(latency * 1000 + duration_us(played * frames)) < 1_000
                            );
                            if played == 0 {
                                assert_eq!(ms, latency);
                            }
                            played += 1;
                            q.playing = true;
                            q.pop(false);
                        }
                        _ => break,
                    }
                }
            }
            assert_eq!(played, 300);
            assert_eq!(q.dropped, 0);
        }
    }

    #[test]
    fn source_pause_with_jitter_across_expiry_recovers_once() {
        for (pause, group) in [
            (300_000, 1),
            (325_000, 1),
            (330_000, 1),
            (285_000, 4),
            (200_000, 8),
        ] {
            let mut q = Queue::new(Duration::from_millis(250));
            let mut setups = 0;
            let mut played = 0;
            for i in 0..2500 {
                let now = if i < 36 {
                    i * 20_000
                } else if group == 1 {
                    i * 20_000 + pause + (i % 2) * 10_000
                } else {
                    // Only the first packet in each batch expires.
                    let last = i + group - 1 - (i - 36) % group;
                    last * 20_000 + pause
                };
                q.push(i * FRAME, &PCM, now);
                if i == 13 {
                    q.event(AudioPlayerEvent::Start, now);
                }
                loop {
                    match q.action(now) {
                        Action::Prepare => {
                            q.prepare = false;
                            setups += 1;
                        }
                        Action::Play(_) => {
                            q.playing = true;
                            q.pop(false);
                            played += 1;
                        }
                        _ => break,
                    }
                }
            }
            assert_eq!(setups, 2);
            assert!(played >= 2490);
        }
    }

    #[test]
    fn fully_recovered_stalls_are_independent() {
        for burst in [1, 4] {
            let mut q = Queue::new(Duration::from_millis(250));
            for i in 0..100 {
                let mut ms = if i < burst { 0 } else { i * 20 };
                for stall in [700, 1100] {
                    if ms >= stall {
                        ms = ms.max(stall + 340);
                    }
                }
                q.push(i * FRAME, &PCM, ms * 1000);
                if i == 13 {
                    q.event(AudioPlayerEvent::Start, ms * 1000);
                }
                loop {
                    match q.action(ms * 1000) {
                        Action::Prepare => q.prepare = false,
                        Action::Play(due) => {
                            assert_eq!(due, 250_000 + duration_us(q.blocks[0].frame));
                            q.playing = true;
                            q.pop(false);
                        }
                        _ => break,
                    }
                }
            }
            assert_eq!(q.dropped, 2);
        }
    }

    #[test]
    fn output_pressure_cannot_erase_startup_prefill() {
        // Use a realistic clock epoch so corrections cannot saturate at zero.
        let base = 3_600_000_000;
        for (width, burst, spacing, delay, blocked, ppm) in [
            (352, 67, 50, 20, 0, 0),
            (352, 69, 50, 5, 0, 0),
            (480, 51, 50, 5, 0, 0),
            (960, 21, 50, 0, 400, 0),
            (960, 11, 50, 0, 700, 0),
            (960, 26, 0, 0, 0, 0),
            (960, 26, 0, 0, 0, 200),
            (352, 69, 0, 0, 0, 0),
        ] {
            let mut q = Queue::new(Duration::from_millis(250));
            let mut input = 0;
            let mut last = None;
            for ms in 0..=5000 {
                let now = base + ms * 1000;
                loop {
                    let fast = input.min(burst - 1);
                    let elapsed = duration_us((input - fast) * width);
                    let at = base + fast * spacing + elapsed - elapsed * ppm / 1_000_000;
                    if at > now {
                        break;
                    }
                    q.push(input * width, &PCM[..width as usize * 4], at);
                    input += 1;
                }
                if ms == 250 + delay {
                    q.event(AudioPlayerEvent::Start, now);
                }
                if (3000..3000 + blocked).contains(&ms) {
                    continue;
                }
                loop {
                    match q.action(now) {
                        Action::Prepare => q.prepare = false,
                        Action::Play(due) => {
                            let frame = q.blocks[0].frame;
                            assert_eq!(due, base + 250_000 + duration_us(frame));
                            last = Some(due);
                            q.playing = true;
                            q.pop(false);
                        }
                        _ => break,
                    }
                }
            }
            assert!(last.unwrap() >= base + 5_000_000);
            if blocked == 0 {
                assert!(q.dropped <= 3);
            }
        }
    }

    #[test]
    fn timestamp_hole_accounts_for_opening_lead_and_actual_packet_size() {
        let width = 352;
        let pcm = &PCM[..4 * width as usize];
        for (prefix, gap, restart) in [(54, 400, true), (27, 735, false)] {
            let mut q = Queue::new(Duration::from_millis(250));
            for i in 0..prefix {
                let at = if restart {
                    i * 50
                } else {
                    duration_us(i * width)
                };
                q.push(i * width, pcm, at);
            }
            let first = prefix * width + gap * 48;
            let at = if restart {
                10_000
            } else {
                duration_us(prefix * width)
            };
            if restart {
                // The receiver sends up to 50 ms of silence for this gap.
                q.push(prefix * width, &[0; 50 * 48 * 4], at);
            }
            let mut played = Vec::new();
            let mut next = 0;
            for ms in 0..=5000 {
                let now = ms * 1000;
                while next < 500 && at + duration_us(next * width) <= now {
                    q.push(first + next * width, pcm, at + duration_us(next * width));
                    next += 1;
                }
                if ms == 250 {
                    q.event(AudioPlayerEvent::Start, now);
                }
                loop {
                    match q.action(now) {
                        Action::Prepare => q.prepare = false,
                        Action::Play(_) => {
                            played.push(q.blocks[0].frame);
                            q.playing = true;
                            q.pop(false);
                        }
                        _ => break,
                    }
                }
            }
            let kept = if restart { 0 } else { prefix as usize };
            assert_eq!(played.len(), kept + 500);
            assert_eq!(played[kept], first);
            assert_eq!(q.dropped, 0);
        }
    }

    fn check_post_gap_playback(width: u64, prefix: u64, gap: u64, batch: u64, arrival: u64) {
        let base = 3_600_000_000;
        let pcm = vec![1; width as usize * 4];
        let mut q = Queue::new(Duration::from_millis(250));
        for i in 0..prefix {
            q.push(i * width, &pcm, base + duration_us(i * width));
        }
        let first = prefix * width + gap;
        let mut next = 0u64;
        let mut opening = 0;
        let mut fresh = 0;
        let mut last_due = 0;
        // Keep sending through the last tick. Draining at end of input
        // would mask a queue that never plays while packets arrive.
        for ms in 0..=4_000 {
            let now = base + ms * 1000;
            loop {
                let at = base + arrival + duration_us(next.saturating_sub(batch - 1) * width);
                if at > now {
                    break;
                }
                q.push(first + next * width, &pcm, at);
                next += 1;
            }
            if ms == 250 {
                q.event(AudioPlayerEvent::Start, now);
            }
            loop {
                match q.action(now) {
                    Action::Prepare => q.prepare = false,
                    Action::Play(due) => {
                        let block = &q.blocks[0];
                        assert!(due > last_due && due <= now + MAX_LEAD_US);
                        last_due = due;
                        if batch == 1 {
                            assert_eq!(due, base + 250_000 + duration_us(block.frame));
                        }
                        if block.frame < first {
                            opening += block.frames();
                        } else {
                            fresh += block.frames();
                        }
                        q.playing = true;
                        q.pop(false);
                    }
                    _ => break,
                }
            }
        }
        assert_eq!(opening, prefix * width);
        assert!(fresh >= 3 * 48_000);
        assert!(q.dropped <= u64::from(batch > 1));
    }

    #[test]
    fn burst_after_a_gap_cannot_starve_playback() {
        check_post_gap_playback(352, 27, 735 * 48, 5, 198_000);
        check_post_gap_playback(480, 19, 735 * 48, 4, 190_000);
    }

    #[test]
    fn split_aac_callback_after_a_gap_keeps_the_opening_and_deadlines() {
        // The first 960 frames can be sent independently of the last 64.
        check_post_gap_playback(1024, 9, 34 * 1024, 1, 188_000);
    }

    #[test]
    fn forward_timestamp_break_primes_on_fresh_audio_before_eviction() {
        for jump in [800_000, 1_000_000, 1_900_000] {
            let mut q = Queue::new(Duration::from_millis(250));
            for i in 0..5 {
                q.push(i * FRAME, &PCM, i * 20_000);
            }
            let fresh = 5 * FRAME + jump * 48 / 1000;
            for i in 0..13 {
                if i == 8 {
                    q.event(AudioPlayerEvent::Start, 250_000);
                }
                q.push(fresh + i * FRAME, &PCM, 100_000 + i * 20_000);
            }
            assert_eq!(q.action(350_000), Action::Prepare);
            q.prepare = false;
            assert_eq!(q.action(350_000), Action::Play(350_000));
            assert_eq!(q.blocks[0].frame, fresh);
            assert_eq!(q.blocks.len(), 13);
        }
    }

    #[test]
    fn oversized_burst_and_gradual_catch_up_do_not_lock_in_lag() {
        for (stall_at, stall, pace) in [
            (0, 600, 0),
            (700, 600, 6),
            (700, 900, 6),
            (700, 2500, 0),
            (700, 2500, 6),
        ] {
            let mut q = Queue::new(Duration::from_millis(250));
            let mut input = 0;
            let mut played = Vec::new();
            for ms in 0..=6000 {
                let now = ms * 1000;
                while input < 275 {
                    let mut at = input * 20;
                    if at >= stall_at {
                        // After an outage release one queued packet every
                        // 'pace' milliseconds until the backlog is gone.
                        at = at.max(stall_at + stall + (at - stall_at) / 20 * pace);
                    }
                    if at > ms {
                        break;
                    }
                    q.push(input * FRAME, &PCM, now);
                    input += 1;
                }
                if ms == 250 + if stall_at == 0 { stall } else { 0 } {
                    q.event(AudioPlayerEvent::Start, now);
                }
                loop {
                    match q.action(now) {
                        Action::Prepare => q.prepare = false,
                        Action::Play(due) => {
                            played.push((q.blocks[0].frame / FRAME, due));
                            q.playing = true;
                            q.pop(false);
                        }
                        _ => break,
                    }
                }
            }
            assert!(played.windows(2).all(|p| p[0].1 < p[1].1));
            assert!(played.len() >= 20);
            for (i, &(packet, due)) in played.iter().rev().take(20).enumerate() {
                assert_eq!(packet, 274 - i as u64);
                assert!(
                    due.abs_diff(packet * 20_000 + 250_000) < 1_000,
                    "{stall_at} {stall} {pace}: {packet} {due}"
                );
            }
        }
    }

    #[test]
    fn radio_can_play_through_a_180_ms_ack_stall_after_priming() {
        let mut q = Queue::new(Duration::from_millis(250));
        for i in 0..=12 {
            q.push(i * FRAME, &PCM, i * 20_000);
        }
        q.prepare = false;
        q.event(AudioPlayerEvent::Start, 250_000);
        assert_eq!(q.action(249_999), Action::Sleep(1));
        for i in 0..=12 {
            assert_eq!(q.action(250_000), Action::Play(250_000 + i * 20_000));
            q.playing = true;
            q.pop(false);
        }
        assert!(q.committed_until >= 250_000 + 180_000);
        // No writable socket for another 180 ms.
        for i in 13..=21 {
            q.push(i * FRAME, &PCM, i * 20_000);
        }
        assert_eq!(q.action(430_000), Action::Play(510_000));
        assert_eq!(q.dropped, 0);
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
            assert!(!clock.observe(i * FRAME, arrival, 250_000, false));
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

    #[tokio::test]
    async fn teardown_retries_stop_after_a_full_socket_drains() {
        let (tx, rx) = std::os::unix::net::UnixDatagram::pair().unwrap();
        tx.set_nonblocking(true).unwrap();
        rx.set_nonblocking(true).unwrap();
        let mut queued = 0;
        while tx.send(&PCM).is_ok() {
            queued += 1;
        }
        let player = Player::new(&tx, Duration::from_millis(250)).unwrap();
        let expected = header(STOP, player.state.stream, 0);
        player.stop(&tx);
        drop(player);
        let mut buf = [0; HEADER];
        for _ in 0..queued {
            rx.recv(&mut buf).unwrap();
        }
        let rx = UnixDatagram::from_std(rx).unwrap();
        let n = tokio::time::timeout(Duration::from_secs(1), rx.recv(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(n, HEADER);
        assert_eq!(buf, expected);
    }
}
