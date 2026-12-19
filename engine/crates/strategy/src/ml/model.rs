//! ONNX model wrapper (feature `ml`): input "features" `[1, n]` f32 → output "p_up" `[1, 1]` f32.
//!
//! Floats here are ML inputs/outputs, never money.

use ort::session::Session;
use ort::value::Tensor;

/// Model input name.
pub const INPUT: &str = "features";
/// Model output name.
pub const OUTPUT: &str = "p_up";

/// A loaded ONNX session. Single-threaded with deterministic compute, so the same model and
/// inputs give the same output on the same machine.
#[derive(Debug)]
pub(crate) struct OnnxModel {
    session: Session,
    n_features: usize,
}

impl OnnxModel {
    /// Loads `path` and checks the input/output names.
    pub(crate) fn load(path: &str, n_features: usize) -> Result<Self, String> {
        let session = Session::builder()
            .map_err(|e| e.to_string())?
            .with_intra_threads(1)
            .map_err(|e| e.to_string())?
            .with_inter_threads(1)
            .map_err(|e| e.to_string())?
            .with_deterministic_compute(true)
            .map_err(|e| e.to_string())?
            .commit_from_file(path)
            .map_err(|e| e.to_string())?;
        if !session.inputs().iter().any(|i| i.name() == INPUT) {
            return Err(format!("model has no input {INPUT:?}"));
        }
        if !session.outputs().iter().any(|o| o.name() == OUTPUT) {
            return Err(format!("model has no output {OUTPUT:?}"));
        }
        Ok(Self {
            session,
            n_features,
        })
    }

    /// P(next close > close) for one feature vector.
    pub(crate) fn predict(&mut self, features: &[f32]) -> Result<f32, String> {
        if features.len() != self.n_features {
            return Err(format!(
                "expected {} features, got {}",
                self.n_features,
                features.len()
            ));
        }
        let input = Tensor::from_array(([1usize, features.len()], features.to_vec()))
            .map_err(|e| e.to_string())?;
        let outputs = self
            .session
            .run(ort::inputs![INPUT => input])
            .map_err(|e| e.to_string())?;
        let value = outputs
            .get(OUTPUT)
            .ok_or_else(|| format!("missing output {OUTPUT:?}"))?;
        let (_, data) = value
            .try_extract_tensor::<f32>()
            .map_err(|e| e.to_string())?;
        let p = *data.first().ok_or("empty output")?;
        if !p.is_finite() {
            return Err(format!("non-finite output {p}"));
        }
        Ok(p)
    }
}
