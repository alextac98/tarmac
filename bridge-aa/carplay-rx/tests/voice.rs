// Exercise the CarPlay call codecs and RTP playback timeline.
use catplay_carplay::{
    audio::{
        AudioStreamBasicDescription, RingSegment,
        codec::{AudioDecoder, AudioDecoderFactory, AudioEncoder, runtime::AudioDecoderDispatch},
    },
    msg::{AudioFormat, AudioType, StreamDescriptionAudio, StreamType},
    rtp::{RtpHeader, RtpPacket, RtpReceiver, play::RtpPlayer},
};
use std::time::{Duration, Instant};

#[test]
fn call_pcm_round_trip_preserves_every_sample() {
    for (audio_format, rate) in [
        (AudioFormat::PCM_16000_MONO, 16000),
        (AudioFormat::PCM_24000_MONO, 24000),
        (AudioFormat::PCM_32000_MONO, 32000),
    ] {
        let stream = StreamDescriptionAudio {
            stream_type: StreamType::MainAudio,
            audio_type: AudioType::Telephony,
            input: true,
            audio_format,
            ..Default::default()
        };
        let mut mic = RtpReceiver::init_codec_record(&stream).unwrap();
        let mut playback = RtpReceiver::init_codec(&stream).unwrap();
        for format in [mic.input_type(), playback.output_type()] {
            assert_eq!((format.sample_rate, format.channels_per_frame), (rate, 1));
        }
        // One 352-frame recorder packet, including both signs and byte orders.
        let samples: [i16; 352] = std::array::from_fn(|i| (i * 397) as i16);
        let mut packet = [0; 704];
        assert_eq!(mic.encode(&samples, &mut packet).unwrap(), (704, 352));
        assert_eq!(packet, samples.map(i16::to_be_bytes).as_flattened());
        let mut decoded = [0; 352];
        assert_eq!(playback.decode(&packet, &mut decoded).unwrap(), (352, 704));
        assert_eq!(decoded, samples);
    }
}

#[test]
fn missing_opus_speech_packet_conceals_exactly_one_frame() {
    for rate in [16000u32, 24000] {
        let codec =
            AudioDecoderDispatch::new(AudioStreamBasicDescription::fill_opus(rate, 1)).unwrap();
        let (mut player, ring) = RtpPlayer::new(
            codec,
            (rate as usize).try_into().unwrap(),
            1usize.try_into().unwrap(),
            Duration::from_millis(60),
            Instant::now(),
        );
        let frames = rate / 50;
        for index in [0, 2] {
            let header = RtpHeader {
                version: 2,
                padding: false,
                extension: false,
                csrc_count: 0,
                marker: false,
                payload_type: 100,
                sequence_number: index as u16,
                timestamp: index * frames,
                ssrc: 0,
            };
            // 20 ms of Opus silence. Omit the middle packet.
            player.push(&RtpPacket::new(header, &[0xf8, 0xff, 0xfe][..]));
        }
        assert_eq!(player.total_written(), 3 * frames as usize);
        assert!(
            ring.iter_segments(3 * frames as usize, false)
                .all(|s| matches!(s, RingSegment::Data(_))),
            "{rate} Hz voice fell back to a gap instead of Opus loss concealment"
        );
    }
}
