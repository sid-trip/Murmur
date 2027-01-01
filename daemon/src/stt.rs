use anyhow::{bail, Context, Result};
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::{Tensor, TensorRef};
use std::path::{Path, PathBuf};

const BLANK_ID: usize = 1024;
const VOCAB_SIZE: usize = 1025;
const NUM_DURATIONS: usize = 5;
const MAX_TOKENS_PER_STEP: usize = 10;
const DECODER_LAYERS: usize = 2;
const DECODER_HIDDEN: usize = 640;
const ENCODER_HIDDEN: usize = 1024;

#[derive(Debug, Clone)]
pub struct ModelPaths {
    pub nemo128: PathBuf,
    pub encoder: PathBuf,
    pub decoder_joint: PathBuf,
    pub vocab: PathBuf,
}

impl ModelPaths {
    /// Auto-discovers `istupakov/parakeet-tdt-0.6b-v2-onnx` snapshot and `nemo128.onnx`.
    pub fn discover() -> Result<Self> {
        let model_dir = if let Some(dir) = std::env::var_os("MURMUR_MODEL_DIR") {
            PathBuf::from(dir)
        } else {
            find_hf_snapshot("models--istupakov--parakeet-tdt-0.6b-v2-onnx")?
        };

        let encoder = model_dir.join("encoder-model.int8.onnx");
        let decoder_joint = model_dir.join("decoder_joint-model.int8.onnx");
        let vocab = model_dir.join("vocab.txt");
        for p in [&encoder, &decoder_joint, &vocab] {
            if !p.is_file() {
                bail!("missing required pv2 file: {}", p.display());
            }
        }

        let nemo128 = find_nemo128(&model_dir)?;

        Ok(Self {
            nemo128,
            encoder,
            decoder_joint,
            vocab,
        })
    }
}

fn find_hf_snapshot(repo_dir_name: &str) -> Result<PathBuf> {
    let hf_hub = if let Some(hub) = std::env::var_os("HF_HUB_CACHE") {
        PathBuf::from(hub)
    } else if let Some(hf_home) = std::env::var_os("HF_HOME") {
        PathBuf::from(hf_home).join("hub")
    } else if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home).join(".cache/huggingface/hub")
    } else {
        bail!("cannot determine HOME or HF_HOME to locate cached pv2 model");
    };

    let snapshots_dir = hf_hub.join(repo_dir_name).join("snapshots");
    let entries = std::fs::read_dir(&snapshots_dir).with_context(|| {
        format!(
            "pv2 snapshot directory not found at {}",
            snapshots_dir.display()
        )
    })?;

    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir()
            && path.join("encoder-model.int8.onnx").is_file()
            && path.join("decoder_joint-model.int8.onnx").is_file()
            && path.join("vocab.txt").is_file()
        {
            return Ok(path);
        }
    }

    bail!(
        "no complete pv2 snapshot found under {}",
        snapshots_dir.display()
    )
}

fn find_nemo128(model_dir: &Path) -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("MURMUR_PREPROCESSOR") {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Ok(pb);
        }
    }

    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("assets/models/nemo128.onnx"));
            candidates.push(dir.join("../assets/models/nemo128.onnx"));
            candidates.push(dir.join("../../assets/models/nemo128.onnx"));
            candidates.push(dir.join("../../../assets/models/nemo128.onnx"));
        }
    }
    candidates.push(PathBuf::from("assets/models/nemo128.onnx"));
    candidates.push(PathBuf::from("../assets/models/nemo128.onnx"));
    candidates.push(model_dir.join("nemo128.onnx"));
    candidates.push(PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../assets/models/nemo128.onnx"
    )));

    for candidate in candidates {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    bail!("could not locate assets/models/nemo128.onnx")
}

/// Persistent in-memory `nemo-parakeet-tdt-0.6b-v2` (`int8`) inference engine.
pub struct ParakeetEngine {
    _env: ort::environment::Environment,
    preprocessor: Session,
    encoder: Session,
    decoder_joint: Session,
    vocab: Vec<String>,
}

fn build_session(
    env: &ort::environment::Environment,
    path: &Path,
    intra: usize,
    inter: usize,
) -> Result<Session> {
    let mut builder = Session::builder(env)
        .map_err(|e| anyhow::anyhow!("Session::builder failed: {e}"))?
        .with_optimization_level(GraphOptimizationLevel::All)
        .map_err(|e| anyhow::anyhow!("with_optimization_level failed: {e}"))?
        .with_intra_threads(intra)
        .map_err(|e| anyhow::anyhow!("with_intra_threads failed: {e}"))?
        .with_inter_threads(inter)
        .map_err(|e| anyhow::anyhow!("with_inter_threads failed: {e}"))?;
    builder
        .commit_from_file(path)
        .map_err(|e| anyhow::anyhow!("failed to load {}: {e}", path.display()))
}

impl ParakeetEngine {
    pub fn load(paths: &ModelPaths) -> Result<Self> {
        let env = ort::init()
            .with_name("murmur")
            .build()
            .context("failed to initialize ORT environment")?;

        let preprocessor = build_session(&env, &paths.nemo128, 1, 1)?;
        let encoder = build_session(&env, &paths.encoder, 6, 1)?;
        let decoder_joint = build_session(&env, &paths.decoder_joint, 6, 1)?;

        let vocab_text = std::fs::read_to_string(&paths.vocab)
            .with_context(|| format!("failed to read {}", paths.vocab.display()))?;
        let vocab = parse_vocab(&vocab_text)?;

        Ok(Self {
            _env: env,
            preprocessor,
            encoder,
            decoder_joint,
            vocab,
        })
    }

    /// Transcribes a mono `16 kHz` `f32` audio buffer into formatted text.
    pub fn transcribe(&mut self, audio_16k: &[f32]) -> Result<String> {
        if audio_16k.is_empty() {
            return Ok(String::new());
        }

        // Pad ultra-short bursts to at least 100 ms (1600 samples) so STFT/subsampling succeeds.
        let mut padded;
        let samples = if audio_16k.len() < 1600 {
            padded = Vec::with_capacity(1600);
            padded.extend_from_slice(audio_16k);
            padded.resize(1600, 0.0);
            &padded[..]
        } else {
            audio_16k
        };

        let n = samples.len();
        let (feat_dims, feat_vec, feat_len) = {
            let wav_tensor = TensorRef::from_array_view(([1usize, n], samples))?;
            let wav_len_tensor = Tensor::from_array(([1usize], vec![n as i64]))?;

            let prep_out = self.preprocessor.run(ort::inputs![
                "waveforms" => wav_tensor,
                "waveforms_lens" => wav_len_tensor,
            ])?;

            let (feat_shape, feat_data) = prep_out["features"].try_extract_tensor::<f32>()?;
            let (_, feat_lens) = prep_out["features_lens"].try_extract_tensor::<i64>()?;
            (
                [
                    feat_shape[0] as usize,
                    feat_shape[1] as usize,
                    feat_shape[2] as usize,
                ],
                feat_data.to_vec(),
                feat_lens[0],
            )
        };

        let (t_enc_total, enc_len, enc_vec) = {
            let feat_tensor = TensorRef::from_array_view((feat_dims, &feat_vec[..]))?;
            let feat_len_tensor = Tensor::from_array(([1usize], vec![feat_len]))?;

            let enc_out = self.encoder.run(ort::inputs![
                "audio_signal" => feat_tensor,
                "length" => feat_len_tensor,
            ])?;

            let (enc_shape, enc_data) = enc_out["outputs"].try_extract_tensor::<f32>()?;
            let (_, enc_lens) = enc_out["encoded_lengths"].try_extract_tensor::<i64>()?;
            let t_enc_total = enc_shape[2] as usize;
            let enc_len = (enc_lens[0] as usize).min(t_enc_total);
            (t_enc_total, enc_len, enc_data.to_vec())
        };

        if enc_len == 0 {
            return Ok(String::new());
        }

        let token_ids = self.decode_tdt_greedy(&enc_vec, t_enc_total, enc_len)?;
        Ok(format_sentencepiece(&token_ids, &self.vocab))
    }

    fn decode_tdt_greedy(
        &mut self,
        enc_data: &[f32],
        t_enc_total: usize,
        enc_len: usize,
    ) -> Result<Vec<usize>> {
        let state_len = DECODER_LAYERS * DECODER_HIDDEN;
        let mut state1 = vec![0.0_f32; state_len];
        let mut state2 = vec![0.0_f32; state_len];
        let mut last_token: i32 = BLANK_ID as i32;
        let mut enc_frame = vec![0.0_f32; ENCODER_HIDDEN];
        let mut tokens = Vec::new();

        let mut t = 0usize;
        while t < enc_len {
            for (c, slot) in enc_frame.iter_mut().enumerate() {
                *slot = enc_data[c * t_enc_total + t];
            }

            let mut emitted_at_step = 0usize;
            loop {
                let enc_t = TensorRef::from_array_view(([1usize, ENCODER_HIDDEN, 1], &enc_frame[..]))?;
                let tgt_t = Tensor::from_array(([1usize, 1], vec![last_token]))?;
                let tgt_len_t = Tensor::from_array(([1usize], vec![1_i32]))?;
                let s1_t = TensorRef::from_array_view(([DECODER_LAYERS, 1, DECODER_HIDDEN], &state1[..]))?;
                let s2_t = TensorRef::from_array_view(([DECODER_LAYERS, 1, DECODER_HIDDEN], &state2[..]))?;

                let dec_out = self.decoder_joint.run(ort::inputs![
                    "encoder_outputs" => enc_t,
                    "targets" => tgt_t,
                    "target_length" => tgt_len_t,
                    "input_states_1" => s1_t,
                    "input_states_2" => s2_t,
                ])?;

                let (_, logits) = dec_out["outputs"].try_extract_tensor::<f32>()?;
                let (token_id, dur_idx) = select_token_and_duration(logits)?;

                if token_id != BLANK_ID {
                    tokens.push(token_id);
                    last_token = token_id as i32;
                    let (_, new_s1) = dec_out["output_states_1"].try_extract_tensor::<f32>()?;
                    let (_, new_s2) = dec_out["output_states_2"].try_extract_tensor::<f32>()?;
                    state1.copy_from_slice(new_s1);
                    state2.copy_from_slice(new_s2);
                    emitted_at_step += 1;
                }

                if token_id == BLANK_ID {
                    t += dur_idx.max(1);
                    break;
                } else if dur_idx > 0 {
                    t += dur_idx;
                    break;
                } else if emitted_at_step >= MAX_TOKENS_PER_STEP {
                    t += 1;
                    break;
                }
            }
        }

        Ok(tokens)
    }
}

pub fn parse_vocab(vocab_text: &str) -> Result<Vec<String>> {
    let mut entries = Vec::new();
    for line in vocab_text.lines() {
        if line.is_empty() {
            continue;
        }
        let Some((tok, id_str)) = line.rsplit_once(' ') else {
            bail!("malformed vocab line: {line:?}");
        };
        let id: usize = id_str
            .parse()
            .with_context(|| format!("invalid vocab id in line: {line:?}"))?;
        if entries.len() <= id {
            entries.resize(id + 1, String::new());
        }
        entries[id] = tok.to_string();
    }
    if entries.len() <= BLANK_ID {
        bail!(
            "vocab too small: expected at least {} entries, got {}",
            BLANK_ID + 1,
            entries.len()
        );
    }
    Ok(entries)
}

pub fn select_token_and_duration(logits: &[f32]) -> Result<(usize, usize)> {
    if logits.len() < VOCAB_SIZE + NUM_DURATIONS {
        bail!(
            "decoder_joint output too short: expected >= {}, got {}",
            VOCAB_SIZE + NUM_DURATIONS,
            logits.len()
        );
    }
    let token_id = argmax(&logits[..VOCAB_SIZE]);
    let dur_idx = argmax(&logits[VOCAB_SIZE..VOCAB_SIZE + NUM_DURATIONS]);
    Ok((token_id, dur_idx))
}

fn argmax(slice: &[f32]) -> usize {
    let mut best_idx = 0usize;
    let mut best_val = f32::NEG_INFINITY;
    for (i, &v) in slice.iter().enumerate() {
        if v > best_val {
            best_val = v;
            best_idx = i;
        }
    }
    best_idx
}

/// Converts SentencePiece token IDs into clean UTF-8 text.
pub fn format_sentencepiece(token_ids: &[usize], vocab: &[String]) -> String {
    let mut out = String::new();
    for &id in token_ids {
        if id == BLANK_ID || id == 0 {
            continue;
        }
        if let Some(tok) = vocab.get(id) {
            for ch in tok.chars() {
                if ch == '\u{2581}' {
                    if !out.is_empty() && !out.ends_with(' ') {
                        out.push(' ');
                    }
                } else {
                    out.push(ch);
                }
            }
        }
    }
    out.trim().to_string()
}

/// Incremental character-diff streaming tracker with a locked prefix and 2-word editable tail.
#[derive(Default)]
pub struct StreamDiff {
    locked_stems: Vec<String>,
    prev_tail_words: Vec<String>,
    emitted_tail: String,
    has_prior_window_output: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamEdit {
    pub backspaces: usize,
    pub append: String,
}

impl StreamDiff {
    pub fn reset_session(&mut self) {
        self.locked_stems.clear();
        self.prev_tail_words.clear();
        self.emitted_tail.clear();
        self.has_prior_window_output = false;
    }

    pub fn finish_window(&mut self) {
        if !self.locked_stems.is_empty() || !self.emitted_tail.is_empty() {
            self.has_prior_window_output = true;
        }
        self.locked_stems.clear();
        self.prev_tail_words.clear();
        self.emitted_tail.clear();
    }

    /// Computes minimal `(backspaces, append)` edit bounded to the unlocked tail.
    pub fn step(&mut self, hyp_text: &str, is_final_window: bool) -> Option<StreamEdit> {
        let mut core = hyp_text.trim();
        if !is_final_window {
            // Avoid typing and backspacing the dummy trailing '.' pv2 appends to partial clips.
            core = core.strip_suffix('.').unwrap_or(core).trim_end();
        }

        let curr_words: Vec<String> = core.split_whitespace().map(ToOwned::to_owned).collect();
        if curr_words.is_empty() {
            if is_final_window {
                self.finish_window();
            }
            return None;
        }

        let tail_start = self.aligned_after_locked(&curr_words);
        let curr_tail_words = &curr_words[tail_start..];
        if curr_tail_words.is_empty() && !is_final_window {
            return None;
        }

        let has_prefix = self.has_prior_window_output || !self.locked_stems.is_empty();
        let tail_str = curr_tail_words.join(" ");
        let target_tail = if tail_str.is_empty() {
            String::new()
        } else if has_prefix {
            format!(" {tail_str}")
        } else {
            tail_str
        };

        let edit = compute_edit(&self.emitted_tail, &target_tail);
        self.emitted_tail = target_tail;

        if is_final_window {
            self.finish_window();
        } else {
            // Lock stabilized prefix words once 2 consecutive previews agree and >= 2 words follow.
            let max_lock = curr_tail_words.len().saturating_sub(2);
            let mut lock_cnt = 0usize;
            while lock_cnt < max_lock
                && lock_cnt < self.prev_tail_words.len()
                && curr_tail_words[lock_cnt] == self.prev_tail_words[lock_cnt]
            {
                lock_cnt += 1;
            }
            if lock_cnt > 0 {
                for w in &curr_tail_words[..lock_cnt] {
                    self.locked_stems.push(word_stem(w));
                }
                let rem = &curr_tail_words[lock_cnt..];
                self.emitted_tail = if rem.is_empty() {
                    String::new()
                } else {
                    format!(" {}", rem.join(" "))
                };
                self.prev_tail_words = rem.to_vec();
            } else {
                self.prev_tail_words = curr_tail_words.to_vec();
            }
        }

        edit
    }

    fn aligned_after_locked(&self, curr_words: &[String]) -> usize {
        let n = self.locked_stems.len();
        if n == 0 {
            return 0;
        }
        if curr_words.len() >= n
            && (0..n).all(|i| word_stem(&curr_words[i]) == self.locked_stems[i])
        {
            return n;
        }

        // Concatenated stem match handles word splits/merges in locked prefix.
        let target: String = self.locked_stems.concat();
        let mut acc = String::new();
        for (i, w) in curr_words.iter().enumerate() {
            acc.push_str(&word_stem(w));
            if acc == target {
                return i + 1;
            }
            if acc.len() > target.len() {
                break;
            }
        }

        let lo = n.saturating_sub(3);
        let hi = (n + 3).min(curr_words.len());

        // 2-stem suffix anchor is unambiguous even if earlier words expanded/contracted.
        if n >= 2 && hi >= lo + 2 {
            let s0 = &self.locked_stems[n - 2];
            let s1 = &self.locked_stems[n - 1];
            for i in (lo..=hi - 2).rev() {
                if &word_stem(&curr_words[i]) == s0 && &word_stem(&curr_words[i + 1]) == s1 {
                    return i + 2;
                }
            }
        }

        // Last locked stem anchor.
        if let Some(last) = self.locked_stems.last() {
            for i in (lo..hi).rev() {
                if &word_stem(&curr_words[i]) == last {
                    return i + 1;
                }
            }
        }

        // Bridge anchor on first unlocked word if last locked stem itself revised (e.g. "Is this" -> "It's").
        if let Some(first_tail) = self.prev_tail_words.first() {
            let first_stem = word_stem(first_tail);
            let t_lo = n.saturating_sub(2);
            let t_hi = (n + 2).min(curr_words.len());
            for i in (t_lo..t_hi).rev() {
                if word_stem(&curr_words[i]) == first_stem {
                    return i;
                }
            }
        }

        n.min(curr_words.len())
    }
}

fn word_stem(w: &str) -> String {
    w.chars()
        .filter(|c| c.is_alphanumeric() || *c == '\'')
        .flat_map(char::to_lowercase)
        .collect()
}

pub fn compute_edit(emitted: &str, target: &str) -> Option<StreamEdit> {
    let mut byte_off = 0usize;
    for (ec, tc) in emitted.chars().zip(target.chars()) {
        if ec != tc {
            break;
        }
        byte_off += ec.len_utf8();
    }
    let backspaces = emitted[byte_off..].chars().count();
    let append = target[byte_off..].to_string();
    if backspaces == 0 && append.is_empty() {
        None
    } else {
        Some(StreamEdit { backspaces, append })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentencepiece_formatting() {
        let mut vocab = vec![String::new(); 1025];
        vocab[0] = "<unk>".into();
        vocab[1] = "\u{2581}Hello".into();
        vocab[2] = ",".into();
        vocab[3] = "\u{2581}world".into();
        vocab[4] = "!".into();
        vocab[1024] = "<blk>".into();

        let text = format_sentencepiece(&[1, 2, 1024, 3, 4, 0], &vocab);
        assert_eq!(text, "Hello, world!");
    }

    #[test]
    fn tdt_logit_selection() {
        let mut logits = vec![-10.0_f32; VOCAB_SIZE + NUM_DURATIONS];
        logits[42] = 5.5;
        logits[VOCAB_SIZE + 3] = 2.0;
        let (tok, dur) = select_token_and_duration(&logits).unwrap();
        assert_eq!(tok, 42);
        assert_eq!(dur, 3);
    }

    #[test]
    fn stream_diff_revises_with_backspaces_and_handles_utf8() {
        let mut sd = StreamDiff::default();
        assert_eq!(
            sd.step("Is this a fixed.", false),
            Some(StreamEdit {
                backspaces: 0,
                append: "Is this a fixed".into(),
            })
        );
        // Second hop agrees on "Is this a" and leaves 2 words ("fixed?") editable; locks "Is this".
        assert_eq!(
            sd.step("Is this a fixed?", false),
            Some(StreamEdit {
                backspaces: 0,
                append: "?".into(),
            })
        );
        // Even if "Is this" contracts to "It's", locked prefix prevents backspacing past "a"!
        assert_eq!(
            sd.step("It's a fixed time interval?", true),
            Some(StreamEdit {
                backspaces: 1,
                append: " time interval?".into(),
            })
        );
        // Next window adds leading space; UTF-8 smart quote backspaces 1 char, not 3 bytes.
        assert_eq!(
            sd.step("It’s", false),
            Some(StreamEdit {
                backspaces: 0,
                append: " It’s".into(),
            })
        );
        assert_eq!(
            sd.step("It's good.", true),
            Some(StreamEdit {
                backspaces: 2,
                append: "'s good.".into(),
            })
        );
    }

    #[test]
    fn vocab_parsing() {
        let mut lines = String::from("<unk> 0\n▁hi 1\n");
        for i in 2..1024 {
            lines.push_str(&format!("t{i} {i}\n"));
        }
        lines.push_str("<blk> 1024\n");
        let v = parse_vocab(&lines).unwrap();
        assert_eq!(v[0], "<unk>");
        assert_eq!(v[1], "▁hi");
        assert_eq!(v[1024], "<blk>");
    }
}
