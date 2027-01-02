use anyhow::{bail, Context, Result};
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::TensorRef;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const PAD_ID: i64 = 0;
const UNK_ID: i64 = 100;
const CLS_ID: i64 = 101;
const SEP_ID: i64 = 102;
const MAX_SEQ_LEN: usize = 64;
const EMBED_DIM: usize = 384;

/// Compact in-process `all-MiniLM-L6-v2` (`int8` ONNX) semantic similarity scorer via `ort`.
pub struct SemanticScorer {
    _env: Option<ort::environment::Environment>,
    session: Session,
    vocab: HashMap<String, i64>,
}

impl SemanticScorer {
    #[cfg(test)]
    pub fn try_load() -> Option<Self> {
        Self::try_load_with_env(None)
    }

    pub fn try_load_with_env(shared_env: Option<&ort::environment::Environment>) -> Option<Self> {
        let (model_path, vocab_path) = discover_minilm_paths()?;
        match Self::load_with_env(&model_path, &vocab_path, shared_env) {
            Ok(s) => {
                eprintln!("[semantic] loaded {}", model_path.display());
                Some(s)
            }
            Err(err) => {
                eprintln!(
                    "[semantic] warning: failed to load {}: {err:#}",
                    model_path.display()
                );
                None
            }
        }
    }

    pub fn load_with_env(
        model_path: &Path,
        vocab_path: &Path,
        shared_env: Option<&ort::environment::Environment>,
    ) -> Result<Self> {
        let owned_env = if shared_env.is_none() {
            Some(
                ort::init()
                    .with_name("murmur-semantic")
                    .build()
                    .context("failed to initialize ORT environment for MiniLM")?,
            )
        } else {
            None
        };
        let env_ref = shared_env
            .or(owned_env.as_ref())
            .expect("ORT environment initialized");
        let session = Session::builder(env_ref)
            .map_err(|e| anyhow::anyhow!("MiniLM Session::builder failed: {e}"))?
            .with_optimization_level(GraphOptimizationLevel::All)
            .map_err(|e| anyhow::anyhow!("MiniLM optimization failed: {e}"))?
            .with_intra_threads(4)
            .map_err(|e| anyhow::anyhow!("MiniLM intra_threads failed: {e}"))?
            .with_inter_threads(1)
            .map_err(|e| anyhow::anyhow!("MiniLM inter_threads failed: {e}"))?
            .commit_from_file(model_path)
            .map_err(|e| anyhow::anyhow!("failed to load {}: {e}", model_path.display()))?;

        let vocab_text = std::fs::read_to_string(vocab_path)
            .with_context(|| format!("failed to read {}", vocab_path.display()))?;
        let mut vocab = HashMap::with_capacity(32_000);
        for (idx, line) in vocab_text.lines().enumerate() {
            if !line.is_empty() {
                vocab.insert(line.to_string(), idx as i64);
            }
        }
        if vocab.is_empty() {
            bail!("empty WordPiece vocab in {}", vocab_path.display());
        }

        Ok(Self {
            _env: owned_env,
            session,
            vocab,
        })
    }

    /// Computes cosine similarity (`-1.0..=1.0`) between `query` and each candidate phrase in one batched pass.
    pub fn similarities(&mut self, query: &str, candidates: &[String]) -> Result<Vec<f32>> {
        if candidates.is_empty() {
            return Ok(Vec::new());
        }

        let mut token_lists = Vec::with_capacity(1 + candidates.len());
        token_lists.push(tokenize_wordpiece(&self.vocab, query, MAX_SEQ_LEN));
        for c in candidates {
            token_lists.push(tokenize_wordpiece(&self.vocab, c, MAX_SEQ_LEN));
        }

        let batch = token_lists.len();
        let seq_len = token_lists.iter().map(Vec::len).max().unwrap_or(2).max(2);
        let mut input_ids = vec![PAD_ID; batch * seq_len];
        let mut attention_mask = vec![0_i64; batch * seq_len];
        let token_type_ids = vec![0_i64; batch * seq_len];

        for (b, toks) in token_lists.iter().enumerate() {
            let row = b * seq_len;
            for (t, &id) in toks.iter().enumerate() {
                input_ids[row + t] = id;
                attention_mask[row + t] = 1;
            }
        }

        let ids_t = TensorRef::from_array_view(([batch, seq_len], &input_ids[..]))?;
        let mask_t = TensorRef::from_array_view(([batch, seq_len], &attention_mask[..]))?;
        let types_t = TensorRef::from_array_view(([batch, seq_len], &token_type_ids[..]))?;

        let out = self.session.run(ort::inputs![
            "input_ids" => ids_t,
            "attention_mask" => mask_t,
            "token_type_ids" => types_t,
        ])?;
        let (shape, data) = out["last_hidden_state"].try_extract_tensor::<f32>()?;
        let hidden = *shape.last().unwrap_or(&0) as usize;
        if hidden != EMBED_DIM || data.len() < batch * seq_len * hidden {
            bail!("unexpected MiniLM output shape: {shape:?}");
        }

        let mut embs = Vec::with_capacity(batch);
        for b in 0..batch {
            let mut vec = [0.0_f32; EMBED_DIM];
            let mut count = 0.0_f32;
            for t in 0..seq_len {
                if attention_mask[b * seq_len + t] == 0 {
                    continue;
                }
                let off = (b * seq_len + t) * EMBED_DIM;
                for d in 0..EMBED_DIM {
                    vec[d] += data[off + d];
                }
                count += 1.0;
            }
            if count > 0.0 {
                let mut norm_sq = 0.0_f32;
                for v in &mut vec {
                    *v /= count;
                    norm_sq += *v * *v;
                }
                let norm = norm_sq.sqrt();
                if norm > 1e-12 {
                    for v in &mut vec {
                        *v /= norm;
                    }
                }
            }
            embs.push(vec);
        }

        let q = &embs[0];
        let mut sims = Vec::with_capacity(candidates.len());
        for cand in &embs[1..] {
            let dot: f32 = q.iter().zip(cand.iter()).map(|(a, b)| a * b).sum();
            sims.push(dot);
        }
        Ok(sims)
    }
}

pub fn discover_minilm_paths() -> Option<(PathBuf, PathBuf)> {
    let mut dirs = Vec::new();
    if let Some(d) = std::env::var_os("MURMUR_MINILM_DIR") {
        dirs.push(PathBuf::from(d));
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        dirs.push(PathBuf::from(xdg).join("murmur/models/minilm"));
    } else if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/murmur/models/minilm"));
    }
    dirs.push(PathBuf::from("/usr/local/share/murmur/models/minilm"));
    dirs.push(PathBuf::from("/usr/share/murmur/models/minilm"));

    for dir in dirs {
        let model = dir.join("model_quantized.onnx");
        let vocab = dir.join("vocab.txt");
        if model.is_file() && vocab.is_file() {
            return Some((model, vocab));
        }
    }
    None
}

fn tokenize_wordpiece(vocab: &HashMap<String, i64>, text: &str, max_len: usize) -> Vec<i64> {
    let mut ids = Vec::with_capacity(max_len);
    ids.push(CLS_ID);

    let mut pretokens = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        let lower: String = ch.to_lowercase().collect();
        if ch.is_whitespace() {
            if !cur.is_empty() {
                pretokens.push(std::mem::take(&mut cur));
            }
        } else if ch.is_ascii_punctuation() {
            if !cur.is_empty() {
                pretokens.push(std::mem::take(&mut cur));
            }
            pretokens.push(lower);
        } else {
            cur.push_str(&lower);
        }
    }
    if !cur.is_empty() {
        pretokens.push(cur);
    }

    for tok in pretokens {
        if ids.len() + 1 >= max_len {
            break;
        }
        if tok.chars().count() > 64 {
            ids.push(UNK_ID);
            continue;
        }
        let mut start = 0usize;
        let mut sub_ids = Vec::new();
        let mut bad = false;
        while start < tok.len() {
            let mut end = tok.len();
            let mut found = None;
            while start < end {
                let piece = if start == 0 {
                    tok[start..end].to_string()
                } else {
                    format!("##{}", &tok[start..end])
                };
                if let Some(&id) = vocab.get(&piece) {
                    found = Some((id, end));
                    break;
                }
                end = tok[..end]
                    .char_indices()
                    .last()
                    .map(|(idx, _)| idx)
                    .unwrap_or(start);
            }
            if let Some((id, next_start)) = found {
                sub_ids.push(id);
                start = next_start;
            } else {
                bad = true;
                break;
            }
        }
        if bad {
            ids.push(UNK_ID);
        } else {
            for id in sub_ids {
                if ids.len() + 1 >= max_len {
                    break;
                }
                ids.push(id);
            }
        }
    }

    ids.push(SEP_ID);
    ids
}

#[cfg(test)]
mod tests {
    use super::SemanticScorer;

    #[test]
    fn minilm_ranks_semantic_paraphrase_highest() {
        let Some(mut scorer) = SemanticScorer::try_load() else {
            return;
        };
        let sims = scorer
            .similarities(
                "super quick",
                &[
                    "It is really fast".into(),
                    "really fast".into(),
                    "fast".into(),
                ],
            )
            .unwrap();
        assert_eq!(sims.len(), 3);
        assert!(sims[1] > sims[0], "expected 'really fast' ({}) > 'It is really fast' ({})", sims[1], sims[0]);
    }
}
