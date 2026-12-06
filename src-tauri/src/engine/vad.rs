use std::sync::LazyLock;

pub const CHUNK: usize = 512;
const CONTEXT: usize = 64;
const INPUT: usize = CONTEXT + CHUNK;
const PADDED: usize = INPUT + CONTEXT;
const WINDOW: usize = 256;
const HOP: usize = 128;
const FRAMES: usize = (PADDED - WINDOW) / HOP + 1;
const BINS: usize = WINDOW / 2 + 1;
const HIDDEN: usize = 128;

static MODEL: LazyLock<Model> = LazyLock::new(|| Model::load(include_bytes!("../../assets/silero_vad_16k.bin")));

pub fn speech_probabilities(samples: &[f32]) -> Vec<f32> {
    let mut state = State::default();
    let mut input = [0.0f32; INPUT];
    samples
        .chunks(CHUNK)
        .map(|chunk| {
            input.copy_within(CHUNK.., 0);
            input[CONTEXT..CONTEXT + chunk.len()].copy_from_slice(chunk);
            input[CONTEXT + chunk.len()..].fill(0.0);
            MODEL.step(&input, &mut state)
        })
        .collect()
}

struct State {
    hidden: [f32; HIDDEN],
    cell: [f32; HIDDEN],
}

impl Default for State {
    fn default() -> Self {
        Self { hidden: [0.0; HIDDEN], cell: [0.0; HIDDEN] }
    }
}

struct Conv {
    weight: Vec<f32>,
    bias: Vec<f32>,
    inputs: usize,
    outputs: usize,
    stride: usize,
}

impl Conv {
    fn apply(&self, input: &[f32], length: usize) -> (Vec<f32>, usize) {
        let out_length = (length - 1) / self.stride + 1;
        let mut output = vec![0.0; self.outputs * out_length];
        for o in 0..self.outputs {
            for t in 0..out_length {
                let mut sum = self.bias[o];
                for i in 0..self.inputs {
                    let kernel = &self.weight[(o * self.inputs + i) * 3..][..3];
                    let row = &input[i * length..][..length];
                    for (k, w) in kernel.iter().enumerate() {
                        if let Some(x) = (t * self.stride + k).checked_sub(1).and_then(|at| row.get(at)) {
                            sum += w * x;
                        }
                    }
                }
                output[o * out_length + t] = sum.max(0.0);
            }
        }
        (output, out_length)
    }
}

struct Weights<'a>(std::slice::ChunksExact<'a, u8>);

impl Weights<'_> {
    fn take(&mut self, count: usize) -> Vec<f32> {
        let values: Vec<f32> = self.0.by_ref().take(count).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        assert_eq!(values.len(), count, "Silero VAD weights are cut short");
        values
    }

    fn conv(&mut self, inputs: usize, outputs: usize, stride: usize) -> Conv {
        Conv { weight: self.take(outputs * inputs * 3), bias: self.take(outputs), inputs, outputs, stride }
    }
}

struct Model {
    basis: Vec<f32>,
    encoder: [Conv; 4],
    weight_ih: Vec<f32>,
    weight_hh: Vec<f32>,
    bias: Vec<f32>,
    out_weight: Vec<f32>,
    out_bias: f32,
}

impl Model {
    fn load(bytes: &[u8]) -> Self {
        let mut weights = Weights(bytes.chunks_exact(4));
        let basis = weights.take(2 * BINS * WINDOW);
        let encoder = [weights.conv(BINS, 128, 1), weights.conv(128, 64, 2), weights.conv(64, 64, 2), weights.conv(64, HIDDEN, 1)];
        let weight_ih = weights.take(4 * HIDDEN * HIDDEN);
        let weight_hh = weights.take(4 * HIDDEN * HIDDEN);
        let (bias_ih, bias_hh) = (weights.take(4 * HIDDEN), weights.take(4 * HIDDEN));
        let out_weight = weights.take(HIDDEN);
        let out_bias = weights.take(1)[0];
        assert!(weights.0.next().is_none(), "Silero VAD weights are longer than the model");
        let bias = bias_ih.iter().zip(&bias_hh).map(|(a, b)| a + b).collect();
        Self { basis, encoder, weight_ih, weight_hh, bias, out_weight, out_bias }
    }

    fn step(&self, input: &[f32; INPUT], state: &mut State) -> f32 {
        let mut padded = [0.0f32; PADDED];
        padded[..INPUT].copy_from_slice(input);
        for i in 0..CONTEXT {
            padded[INPUT + i] = input[INPUT - 2 - i];
        }
        let mut features = vec![0.0f32; BINS * FRAMES];
        for t in 0..FRAMES {
            let frame = &padded[t * HOP..][..WINDOW];
            let project = |k: usize| self.basis[k * WINDOW..][..WINDOW].iter().zip(frame).map(|(b, x)| b * x).sum::<f32>();
            for bin in 0..BINS {
                features[bin * FRAMES + t] = project(bin).hypot(project(BINS + bin));
            }
        }
        let (mut x, mut length) = (features, FRAMES);
        for conv in &self.encoder {
            (x, length) = conv.apply(&x, length);
        }
        let encoded: Vec<f32> = (0..HIDDEN).map(|c| x[c * length]).collect();

        let gate = |g: usize| {
            let row = |w: &[f32], v: &[f32]| w[g * HIDDEN..][..HIDDEN].iter().zip(v).map(|(a, b)| a * b).sum::<f32>();
            self.bias[g] + row(&self.weight_ih, &encoded) + row(&self.weight_hh, &state.hidden)
        };
        let gates: Vec<f32> = (0..4 * HIDDEN).map(gate).collect();
        for h in 0..HIDDEN {
            let (i, f) = (sigmoid(gates[h]), sigmoid(gates[HIDDEN + h]));
            let (g, o) = (gates[2 * HIDDEN + h].tanh(), sigmoid(gates[3 * HIDDEN + h]));
            state.cell[h] = f * state.cell[h] + i * g;
            state.hidden[h] = o * state.cell[h].tanh();
        }
        let logit: f32 = self.out_bias + self.out_weight.iter().zip(&state.hidden).map(|(w, h)| w * h.max(0.0)).sum::<f32>();
        sigmoid(logit)
    }
}

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_onnx_reference_on_speech() {
        let samples = crate::engine::decode(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/fixtures/jfk.opus"))).unwrap();
        let expected: Vec<f32> =
            serde_json::from_str(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/fixtures/jfk-vad.json"))).unwrap();
        let actual = speech_probabilities(&samples);
        assert_eq!(actual.len(), expected.len());
        let worst = actual.iter().zip(&expected).map(|(a, e)| (a - e).abs()).fold(0.0, f32::max);
        assert!(worst < 1e-3, "largest difference from onnxruntime: {worst}");
    }

    #[test]
    fn silence_is_not_speech() {
        assert!(speech_probabilities(&vec![0.0; 16_000]).iter().all(|p| *p < 0.1));
    }
}
