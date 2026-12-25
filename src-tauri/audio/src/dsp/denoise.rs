use super::{Effect, Frame};
use crate::settings::PARAMS;
use nnnoiseless::DenoiseState;

const N: usize = DenoiseState::FRAME_SIZE;

/// RNNoise. It works on 10 ms at a time and answers one block later, so sound
/// comes out 20 ms late.
pub struct Denoise {
    wet: f32,
    nets: [Box<DenoiseState<'static>>; 2],
    input: [[f32; N]; 2],
    dry: [[f32; N]; 2],
    output: [[f32; N]; 2],
    at: usize,
}

impl Default for Denoise {
    fn default() -> Self {
        Self {
            wet: 1.0,
            nets: [DenoiseState::new(), DenoiseState::new()],
            input: [[0.0; N]; 2],
            dry: [[0.0; N]; 2],
            output: [[0.0; N]; 2],
            at: 0,
        }
    }
}

/// The network expects 16-bit sized numbers.
const SCALE: f32 = 32768.0;

impl Denoise {
    fn turn(&mut self) {
        // Most mics are the same on both sides, so one network will do.
        let mono = self.input[0] == self.input[1];
        for c in 0..2 {
            if c == 1 && mono {
                self.output[1] = self.output[0];
                self.dry[1] = self.input[1];
                break;
            }
            let mut clean = [0.0; N];
            let loud = self.input[c].map(|s| s * SCALE);
            self.nets[c].process_frame(&mut clean, &loud);
            for i in 0..N {
                self.output[c][i] = self.dry[c][i] * (1.0 - self.wet) + clean[i] / SCALE * self.wet;
            }
            self.dry[c] = self.input[c];
        }
    }
}

impl Effect for Denoise {
    fn set(&mut self, p: &[f32; PARAMS]) {
        self.wet = (p[0] / 100.0).clamp(0.0, 1.0);
    }

    fn process(&mut self, block: &mut [Frame]) {
        for f in block {
            for c in 0..2 {
                self.input[c][self.at] = f[c];
                f[c] = self.output[c][self.at];
            }
            self.at += 1;
            if self.at == N {
                self.at = 0;
                self.turn();
            }
        }
    }

    fn reset(&mut self) {
        // The networks settle within a few frames, so only the buffers matter.
        self.input = [[0.0; N]; 2];
        self.dry = [[0.0; N]; 2];
        self.output = [[0.0; N]; 2];
        self.at = 0;
    }
}
