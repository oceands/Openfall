/// End a push-to-talk utterance after sustained speech and a natural pause.
#[derive(Default)]
pub struct VoiceEndpoint {
    frames: u32,
    speech_frames: u32,
    quiet_frames: u32,
    noise_floor: f64,
}

#[derive(PartialEq, Eq, Debug)]
pub enum Endpoint { Listening, Complete, NoSpeech }

impl VoiceEndpoint {
    pub fn observe(&mut self, rms: f64, samples: usize) -> Endpoint {
        let frames = (samples as u32 / 320).max(1);
        let rms = if rms.is_finite() { rms.max(0.0) } else { 0.0 };
        self.frames += frames;
        let threshold = (self.noise_floor * 3.0).clamp(0.009, 0.045);
        if rms >= threshold {
            self.speech_frames += frames;
            self.quiet_frames = 0;
        } else {
            self.quiet_frames += frames;
            self.noise_floor = self.noise_floor * 0.98 + rms.min(0.015) * 0.02;
        }
        if self.speech_frames >= 8 && (self.quiet_frames >= 70 || self.frames >= 2700) {
            Endpoint::Complete
        } else if self.speech_frames < 8 && self.frames >= 500 {
            Endpoint::NoSpeech
        } else {
            Endpoint::Listening
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn endpoint_requires_speech_and_a_sustained_pause() {
        let mut endpoint = VoiceEndpoint::default();
        for _ in 0..15 { assert_eq!(endpoint.observe(0.08, 320), Endpoint::Listening); }
        for _ in 0..50 { assert_eq!(endpoint.observe(0.001, 320), Endpoint::Listening); }
        assert_eq!(endpoint.observe(0.05, 320), Endpoint::Listening);
        for _ in 0..69 { assert_eq!(endpoint.observe(0.001, 320), Endpoint::Listening); }
        assert_eq!(endpoint.observe(0.001, 320), Endpoint::Complete);
        let mut empty = VoiceEndpoint::default();
        for _ in 0..499 { assert_eq!(empty.observe(0.001, 320), Endpoint::Listening); }
        assert_eq!(empty.observe(0.001, 320), Endpoint::NoSpeech);
    }
}
