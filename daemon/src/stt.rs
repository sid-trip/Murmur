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

    let in_model_dir = model_dir.join("nemo128.onnx");
    if in_model_dir.is_file() {
        return Ok(in_model_dir);
    }

    crate::find_bundled_asset("models/nemo128.onnx")
        .context("could not locate assets/models/nemo128.onnx")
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

    pub fn ort_env(&self) -> &ort::environment::Environment {
        &self._env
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

/// Converts SentencePiece token IDs into clean, sanitized UTF-8 text.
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
    sanitize_transcript(&out)
}

/// Deterministic cleanup for common Parakeet TDT decoding glitches and spoken formatting commands.
pub fn sanitize_transcript(raw: &str) -> String {
    let filtered = filter_and_normalize_ws(raw);
    if filtered.is_empty() {
        return String::new();
    }
    let pre = fix_punctuation_spacing_pre(&filtered);
    let cleaned = clean_word_tokens(&pre);
    if cleaned.is_empty() {
        return String::new();
    }
    let spaced = fix_punctuation_spacing_post(&cleaned);
    let out = apply_spoken_formatting_commands(&spaced);
    if out
        .chars()
        .any(|c| c.is_alphanumeric() || matches!(c, '\n' | '?' | '!'))
    {
        out
    } else {
        String::new()
    }
}

fn is_allowed_transcript_char(c: char) -> bool {
    c.is_ascii_graphic()
        || c == ' '
        || ('\u{00C0}'..='\u{024F}').contains(&c)
        || matches!(c, '’' | '‘' | '“' | '”' | '—' | '–' | '…')
}

fn filter_and_normalize_ws(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = true;
    for ch in raw.chars() {
        let mapped = if ch.is_whitespace() || !is_allowed_transcript_char(ch) {
            ' '
        } else {
            ch
        };
        if mapped == ' ' {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(mapped);
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn is_attaching_punct(c: char) -> bool {
    matches!(c, ',' | '.' | '?' | '!' | ';' | ':' | '%')
}

fn is_contraction_suffix(rest: &str) -> bool {
    let suffix: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    matches!(suffix.as_str(), "s" | "t" | "m" | "re" | "ve" | "ll" | "d")
}

fn fix_punctuation_spacing_pre(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == ' ' && i + 1 < chars.len() {
            let next = chars[i + 1];
            if is_attaching_punct(next) {
                i += 1;
                continue;
            }
            if matches!(next, '\'' | '’')
                && out.chars().last().is_some_and(|c| c.is_alphanumeric())
            {
                let rest: String = chars[i + 2..].iter().collect();
                if is_contraction_suffix(&rest) {
                    i += 1;
                    continue;
                }
            }
        }
        // Collapse duplicate comma/period pairs (keep '...' ellipsis intact).
        if matches!(ch, ',' | '.') && out.ends_with(',') {
            if ch == '.' {
                out.pop();
                out.push('.');
            }
            i += 1;
            continue;
        }
        if ch == ',' && out.ends_with('.') {
            i += 1;
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn split_token_edges(tok: &str) -> (&str, &str, &str) {
    let start = tok
        .char_indices()
        .find(|&(_, c)| c.is_alphanumeric())
        .map(|(i, _)| i)
        .unwrap_or(tok.len());
    let end = tok
        .char_indices()
        .rev()
        .find(|&(_, c)| c.is_alphanumeric())
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(start);
    if start >= end {
        ("", tok, "")
    } else {
        (&tok[..start], &tok[start..end], &tok[end..])
    }
}

fn is_filler_word(core: &str) -> bool {
    matches!(
        core.to_ascii_lowercase().as_str(),
        "uh" | "uhh" | "um" | "umm" | "erm" | "hmm"
    )
}

fn is_valid_english_double(lower: &str) -> bool {
    matches!(lower, "had" | "that")
}

fn fix_pronoun_i(core: &str) -> Option<String> {
    let lower = core.to_ascii_lowercase();
    if lower == "i"
        || matches!(
            lower.as_str(),
            "i'm" | "i've" | "i'll" | "i'd" | "i’m" | "i’ve" | "i’ll" | "i’d"
        )
    {
        let mut s = String::with_capacity(core.len());
        s.push('I');
        s.push_str(&core[1..]);
        Some(s)
    } else {
        None
    }
}

fn clean_word_tokens(s: &str) -> String {
    let mut kept: Vec<String> = Vec::new();
    let mut prev_core_lower: Option<String> = None;
    let mut prev_had_trailing_punct = false;

    for raw_tok in s.split(' ') {
        if raw_tok.is_empty() {
            continue;
        }
        let (lead, core, trail) = split_token_edges(raw_tok);
        if core.is_empty() {
            if let Some(last) = kept.last_mut() {
                last.push_str(raw_tok);
                prev_had_trailing_punct = true;
            }
            continue;
        }

        if lead.is_empty() && is_filler_word(core) {
            if let Some(last) = kept.last_mut() {
                if !prev_had_trailing_punct
                    && trail.chars().any(|c| matches!(c, '.' | '?' | '!'))
                {
                    if let Some(p) = trail.chars().find(|c| matches!(c, '.' | '?' | '!')) {
                        last.push(p);
                        prev_had_trailing_punct = true;
                    }
                }
            }
            continue;
        }

        let fixed_core = fix_pronoun_i(core).unwrap_or_else(|| core.to_string());
        let core_lower = fixed_core.to_ascii_lowercase();

        if lead.is_empty()
            && !prev_had_trailing_punct
            && prev_core_lower.as_deref() == Some(core_lower.as_str())
            && !is_valid_english_double(&core_lower)
        {
            if !trail.is_empty() {
                if let Some(last) = kept.last_mut() {
                    last.push_str(trail);
                }
                prev_had_trailing_punct = true;
            }
            continue;
        }

        let mut rebuilt = String::with_capacity(raw_tok.len());
        rebuilt.push_str(lead);
        rebuilt.push_str(&fixed_core);
        rebuilt.push_str(trail);
        prev_core_lower = Some(core_lower);
        prev_had_trailing_punct = !trail.is_empty();
        kept.push(rebuilt);
    }

    kept.join(" ")
}

fn fix_punctuation_spacing_post(s: &str) -> String {
    let trimmed = s.trim_start_matches(|c: char| matches!(c, ',' | ';' | ':')).trim();
    let chars: Vec<char> = trimmed.chars().collect();
    let mut out = String::with_capacity(trimmed.len() + 8);
    let mut cap_next = true;

    for (i, &ch) in chars.iter().enumerate() {
        let out_ch = if cap_next && ch.is_ascii_lowercase() {
            cap_next = false;
            ch.to_ascii_uppercase()
        } else {
            if ch.is_alphanumeric() {
                cap_next = false;
            }
            ch
        };
        out.push(out_ch);

        let mut inserted_space = false;
        if let Some(&next) = chars.get(i + 1) {
            let need_space = (matches!(ch, ',' | ';' | '?' | '!') && next.is_ascii_alphabetic())
                || (ch == '.'
                    && i > 0
                    && chars[i - 1].is_ascii_alphabetic()
                    && next.is_ascii_uppercase());
            if need_space {
                out.push(' ');
                inserted_space = true;
            }
        }

        if matches!(ch, '.' | '?' | '!') && (inserted_space || chars.get(i + 1) == Some(&' ')) {
            cap_next = true;
        }
    }

    out
}

fn is_noun_determiner(core_lower: &str) -> bool {
    matches!(
        core_lower,
        "a" | "an"
            | "the"
            | "this"
            | "that"
            | "my"
            | "your"
            | "our"
            | "their"
            | "his"
            | "her"
            | "one"
            | "two"
            | "every"
            | "each"
    )
}

/// Converts spoken `"new line"` / `"new paragraph"` commands into `\n` / `\n\n` while avoiding noun phrases like `"a new line of code"`.
fn apply_spoken_formatting_commands(s: &str) -> String {
    let tokens: Vec<&str> = s.split(' ').filter(|t| !t.is_empty()).collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0usize;
    let mut cap_next = false;

    while i < tokens.len() {
        if i + 1 < tokens.len() {
            let (l1, c1, t1) = split_token_edges(tokens[i]);
            let (l2, c2, t2) = split_token_edges(tokens[i + 1]);
            let c1_l = c1.to_ascii_lowercase();
            let c2_l = c2.to_ascii_lowercase();
            let prev_det = || {
                i > 0 && {
                    let (_, pc, pt) = split_token_edges(tokens[i - 1]);
                    pt.is_empty() && is_noun_determiner(&pc.to_ascii_lowercase())
                }
            };
            let is_nl_cmd = l1.is_empty()
                && t1.is_empty()
                && l2.is_empty()
                && c1_l == "new"
                && (c2_l == "line" || c2_l == "paragraph");

            if is_nl_cmd {
                let prev_punct = i == 0
                    || tokens[i - 1]
                        .chars()
                        .last()
                        .is_some_and(|c| matches!(c, ',' | '.' | '?' | '!' | ';' | ':'));
                let next_punct_or_end = i + 2 == tokens.len() || !t2.is_empty();

                if !prev_det() && (prev_punct || next_punct_or_end) {
                    // Strip trailing comma/space right before the command; preserve .?!
                    while out.ends_with(' ') || out.ends_with(',') {
                        out.pop();
                    }
                    out.push_str(if c2_l == "paragraph" { "\n\n" } else { "\n" });
                    cap_next = true;
                    i += 2;
                    continue;
                }
            }

            let spoken_punct =
                if l1.is_empty() && (t1.is_empty() || matches!(t1, "," | ".")) && l2.is_empty() {
                    match (c1_l.as_str(), c2_l.as_str()) {
                        ("question", "mark") => Some('?'),
                        ("exclamation", "mark" | "point") => Some('!'),
                        _ => None,
                    }
                } else {
                    None
                };
            if let Some(punct) = spoken_punct {
                if !prev_det() {
                    while out.ends_with(|c: char| matches!(c, ' ' | ',' | '.' | '?' | '!')) {
                        out.pop();
                    }
                    out.push(punct);
                    cap_next = true;
                    i += 2;
                    continue;
                }
            }
        }

        if !out.is_empty() && !out.ends_with('\n') {
            out.push(' ');
        }
        let tok = tokens[i];
        if cap_next {
            let mut pushed = false;
            for ch in tok.chars() {
                if !pushed && ch.is_ascii_lowercase() {
                    out.push(ch.to_ascii_uppercase());
                    pushed = true;
                } else {
                    if ch.is_alphanumeric() {
                        pushed = true;
                    }
                    out.push(ch);
                }
            }
            cap_next = false;
        } else {
            out.push_str(tok);
        }
        i += 1;
    }

    out
}

/// Incremental streaming tracker: locks agreed words into `session_text` for the drop-down pill and final rewrite.
#[derive(Default)]
pub struct StreamDiff {
    locked_stems: Vec<String>,
    prev_tail_words: Vec<String>,
    session_text: String,
    window_injected_chars: usize,
    window_history: Vec<usize>,
    prev_ended_with_newline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamEdit {
    pub backspaces: usize,
    pub append: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StreamStep {
    pub edit: Option<StreamEdit>,
    pub draft: String,
}

impl StreamDiff {
    pub fn reset_session(&mut self) {
        self.locked_stems.clear();
        self.prev_tail_words.clear();
        self.session_text.clear();
        self.window_injected_chars = 0;
        self.window_history.clear();
        self.prev_ended_with_newline = false;
    }

    pub fn take_session_text(&mut self) -> String {
        let out = std::mem::take(&mut self.session_text);
        self.reset_session();
        out
    }

    fn apply_to_session(&mut self, edit: &StreamEdit) {
        for _ in 0..edit.backspaces {
            self.session_text.pop();
        }
        if edit.backspaces == 0
            && edit.append.starts_with(['?', '!'])
            && !self.session_text.ends_with("..")
            && self.session_text.ends_with(['.', ','])
        {
            self.session_text.pop();
        }
        self.session_text.push_str(&edit.append);
    }

    fn reset_window(&mut self) {
        self.locked_stems.clear();
        self.prev_tail_words.clear();
        self.window_injected_chars = 0;
    }

    fn has_prior_output(&self) -> bool {
        !self.window_history.is_empty() || self.window_injected_chars > 0
    }

    /// Computes next `(app_edit, pill_text)` step and updates buffered `session_text`.
    pub fn step(&mut self, hyp_text: &str, is_final_window: bool) -> StreamStep {
        self.step_with(hyp_text, is_final_window, None)
    }

    /// Computes next `(app_edit, pill_text)` step, optionally using `semantic` embeddings for self-correction splices.
    pub fn step_with(
        &mut self,
        hyp_text: &str,
        is_final_window: bool,
        semantic: Option<&mut crate::semantic::SemanticScorer>,
    ) -> StreamStep {
        let mut core = hyp_text.trim_matches(' ');
        if !is_final_window && !core.ends_with('\n') {
            // Avoid locking/emitting the dummy trailing '.' pv2 appends to partial clips.
            core = core.strip_suffix('.').unwrap_or(core).trim_end_matches(' ');
        }

        if let Some((before_empty, after_text)) = split_scratch_that(core) {
            if !is_final_window {
                return StreamStep {
                    edit: None,
                    draft: self.session_text.clone(),
                };
            }
            let bs = if before_empty && self.window_injected_chars == 0 {
                self.window_history.pop().unwrap_or(0)
            } else {
                self.window_injected_chars
            };
            self.reset_window();
            let after_tokens = tokenize_words(after_text);
            let append = if after_tokens.is_empty() {
                String::new()
            } else {
                format_tokens(&after_tokens, !self.window_history.is_empty())
            };
            if !append.is_empty() {
                self.window_history.push(append.chars().count());
                self.prev_ended_with_newline = append.ends_with('\n');
            } else {
                self.prev_ended_with_newline = false;
            }
            let edit = if bs == 0 && append.is_empty() {
                None
            } else {
                let e = StreamEdit {
                    backspaces: bs,
                    append,
                };
                self.apply_to_session(&e);
                Some(e)
            };
            return StreamStep {
                edit,
                draft: self.session_text.clone(),
            };
        }

        let curr_words = tokenize_words(core);
        if curr_words.is_empty() {
            if is_final_window {
                if self.window_injected_chars > 0 {
                    self.window_history.push(self.window_injected_chars);
                }
                self.reset_window();
            }
            return StreamStep {
                edit: None,
                draft: self.session_text.clone(),
            };
        }

        let tail_start = self.aligned_after_locked(&curr_words);
        let curr_tail_words = &curr_words[tail_start..];
        if curr_tail_words.is_empty() && !is_final_window {
            return StreamStep {
                edit: None,
                draft: self.session_text.clone(),
            };
        }

        if is_final_window {
            let append = format_tokens(
                curr_tail_words,
                self.has_prior_output() && !self.prev_ended_with_newline,
            );
            let total_win = self.window_injected_chars + append.chars().count();
            if total_win > 0 {
                self.window_history.push(total_win);
            }
            if !append.is_empty() {
                self.prev_ended_with_newline = append.ends_with('\n');
            }
            self.reset_window();
            let edit = if append.is_empty() {
                None
            } else {
                let e = StreamEdit {
                    backspaces: 0,
                    append,
                };
                self.apply_to_session(&e);
                Some(e)
            };
            let formatted: String = self
                .session_text
                .split('\n')
                .map(apply_spoken_formatting_commands)
                .collect::<Vec<_>>()
                .join("\n");
            let corrected = apply_self_corrections_with(&formatted, semantic);
            if corrected != self.session_text {
                self.session_text = corrected;
                self.window_history.clear();
                let chars = self.session_text.chars().count();
                if chars > 0 {
                    self.window_history.push(chars);
                }
                self.prev_ended_with_newline = self.session_text.ends_with('\n');
            }
            return StreamStep {
                edit,
                draft: self.session_text.clone(),
            };
        }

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
            let locked_slice = &curr_tail_words[..lock_cnt];
            let append = format_tokens(
                locked_slice,
                self.has_prior_output() && !self.prev_ended_with_newline,
            );
            for w in locked_slice {
                self.locked_stems.push(word_stem(w));
            }
            if !append.is_empty() {
                self.window_injected_chars += append.chars().count();
                self.prev_ended_with_newline = append.ends_with('\n');
            }
            let rem = &curr_tail_words[lock_cnt..];
            self.prev_tail_words = rem.to_vec();
            let edit = if append.is_empty() {
                None
            } else {
                let e = StreamEdit {
                    backspaces: 0,
                    append,
                };
                self.apply_to_session(&e);
                Some(e)
            };
            StreamStep {
                edit,
                draft: self.session_text.clone(),
            }
        } else {
            self.prev_tail_words = curr_tail_words.to_vec();
            StreamStep {
                edit: None,
                draft: self.session_text.clone(),
            }
        }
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

        // Penultimate locked stem + possible contracted revision of last locked stem (e.g. "what I" -> "what I'm").
        if n >= 2 {
            let penult = &self.locked_stems[n - 2];
            let last = &self.locked_stems[n - 1];
            for i in (lo..hi).rev() {
                if &word_stem(&curr_words[i]) == penult {
                    let next_looks_like_rev = curr_words.get(i + 1).is_some_and(|w| {
                        let st = word_stem(w);
                        !st.is_empty() && last.chars().next() == st.chars().next()
                    });
                    return (i + if next_looks_like_rev { 2 } else { 1 }).min(curr_words.len());
                }
            }
        }

        // Bridge anchor on any unlocked tail word if locked suffix revised together.
        for tail_w in &self.prev_tail_words {
            let tail_stem = word_stem(tail_w);
            if tail_stem.is_empty() {
                continue;
            }
            let t_lo = n.saturating_sub(3);
            let t_hi = (n + 3).min(curr_words.len());
            for i in (t_lo..t_hi).rev() {
                if word_stem(&curr_words[i]) == tail_stem {
                    return i;
                }
            }
        }

        // Conservative prefix match fallback: never jump past words if prefix shrank.
        let mut matched = 0usize;
        while matched < n && matched < curr_words.len() && word_stem(&curr_words[matched]) == self.locked_stems[matched] {
            matched += 1;
        }
        matched
    }
}

fn word_spans(s: &str) -> Vec<(usize, usize, &str)> {
    let mut v = Vec::new();
    let mut start = None;
    for (idx, ch) in s.char_indices() {
        if ch.is_whitespace() {
            if let Some(s_idx) = start.take() {
                v.push((s_idx, idx, &s[s_idx..idx]));
            }
        } else if start.is_none() {
            start = Some(idx);
        }
    }
    if let Some(s_idx) = start {
        v.push((s_idx, s.len(), &s[s_idx..]));
    }
    v
}

fn split_scratch_that(core: &str) -> Option<(bool, &str)> {
    let words = word_spans(core);
    for i in (0..words.len().saturating_sub(1)).rev() {
        let (l1, c1, t1) = split_token_edges(words[i].2);
        let (l2, c2, _) = split_token_edges(words[i + 1].2);
        if l1.is_empty()
            && t1.is_empty()
            && l2.is_empty()
            && c1.eq_ignore_ascii_case("scratch")
            && c2.eq_ignore_ascii_case("that")
        {
            let before_empty = words[..i].iter().all(|w| split_token_edges(w.2).1.is_empty());
            let after = core[words[i + 1].1..].trim_start_matches(|c: char| {
                c.is_whitespace() || matches!(c, ',' | '.' | ';' | ':')
            });
            return Some((before_empty, after));
        }
    }
    None
}

fn is_digits_only(core: &str) -> bool {
    !core.is_empty() && core.chars().all(|c| c.is_ascii_digit())
}

fn starts_upper_word(core: &str) -> bool {
    core.chars().next().is_some_and(|c| c.is_ascii_uppercase())
}

fn token_type_match(a: &str, b: &str) -> bool {
    let (_, ca, _) = split_token_edges(a);
    let (_, cb, _) = split_token_edges(b);
    if ca.is_empty() || cb.is_empty() {
        return false;
    }
    (is_digits_only(ca) && is_digits_only(cb))
        || (starts_upper_word(ca) && starts_upper_word(cb) && !ca.eq_ignore_ascii_case("i"))
}

fn find_best_splice(
    before_words: &[(usize, usize, &str)],
    after_words: &[(usize, usize, &str)],
    sem_sims: Option<&[f32]>,
) -> (usize, f32) {
    if before_words.is_empty() || after_words.is_empty() {
        return (0, 0.0);
    }
    let a_stems: Vec<String> = after_words.iter().map(|w| word_stem(w.2)).collect();
    let a_len = after_words.len();
    let mut best_k = 0usize;
    let mut best_score = f32::NEG_INFINITY;

    for k in 0..before_words.len() {
        let rep = &before_words[k..];
        let r_len = rep.len();
        let r_stems: Vec<String> = rep.iter().map(|w| word_stem(w.2)).collect();

        let mut score = 0.0_f32;
        if !r_stems[0].is_empty() && r_stems[0] == a_stems[0] {
            score += 4.0;
        }
        if r_len >= 2
            && a_len >= 2
            && !r_stems[r_len - 1].is_empty()
            && r_stems[r_len - 1] == a_stems[a_len - 1]
        {
            score += 3.0;
        }
        let shared = a_stems
            .iter()
            .filter(|s| !s.is_empty() && r_stems.contains(s))
            .count();
        score += (shared as f32) * 2.0;

        if r_len == 1 && a_len == 1 && token_type_match(rep[0].2, after_words[0].2) {
            score += 2.5;
        } else if r_len >= 1
            && a_len >= 1
            && (r_len as isize - a_len as isize).abs() <= 1
            && token_type_match(rep[r_len - 1].2, after_words[a_len - 1].2)
        {
            score += 1.5;
        }

        if let Some(sims) = sem_sims {
            score += sims.get(k).copied().unwrap_or(0.0).max(0.0) * 6.5;
        }

        score -= 0.35 * (r_len as f32 - a_len as f32).abs();
        if score > best_score {
            best_score = score;
            best_k = k;
        }
    }
    (best_k, best_score)
}

#[cfg(test)]
fn apply_self_corrections(s: &str) -> String {
    apply_self_corrections_with(s, None)
}

/// Resolves spoken self-correction cues (`"no, wait"`, `"no, actually"`, `"wait, no"`, `"actually, no"`, `"or rather"`, and anchored `"I mean"`) using word/type similarity and optional MiniLM embeddings to splice cleanly inside the preceding sentence.
fn apply_self_corrections_with(
    s: &str,
    mut semantic: Option<&mut crate::semantic::SemanticScorer>,
) -> String {
    let mut cur = s.to_string();
    let mut search_from_word = 1usize;

    loop {
        let words = word_spans(&cur);
        let mut hit = None;
        for i in search_from_word..words.len().saturating_sub(1) {
            let (l1, c1, t1) = split_token_edges(words[i].2);
            let (l2, c2, t2) = split_token_edges(words[i + 1].2);
            if !l1.is_empty() || !l2.is_empty() || !(t1.is_empty() || t1 == ",") {
                continue;
            }
            let is_strong = (c1.eq_ignore_ascii_case("no")
                && (c2.eq_ignore_ascii_case("wait") || c2.eq_ignore_ascii_case("actually")))
                || ((c1.eq_ignore_ascii_case("wait") || c1.eq_ignore_ascii_case("actually"))
                    && c2.eq_ignore_ascii_case("no"))
                || (c1.eq_ignore_ascii_case("or") && c2.eq_ignore_ascii_case("rather"));
            let is_soft = (c1.eq_ignore_ascii_case("i") && c2.eq_ignore_ascii_case("mean"))
                && t1.is_empty();
            if !is_strong && !is_soft {
                continue;
            }
            let prev_punct = words[i - 1]
                .2
                .chars()
                .last()
                .is_some_and(|c| matches!(c, ',' | '.' | '?' | '!' | ';' | ':'));
            let next_punct_or_end = !t2.is_empty() || i + 2 == words.len();
            if prev_punct || next_punct_or_end {
                hit = Some((i, words[i].0, words[i + 1].1, is_soft));
                break;
            }
        }
        let Some((cue_word_idx, cue_start, cue_end, is_soft)) = hit else {
            break;
        };

        let before_raw = cur[..cue_start].trim_end();
        let before_trimmed = before_raw.trim_end_matches(|c: char| matches!(c, '.' | '?' | '!' | ',' | ';'));
        let sent_start = before_trimmed
            .rfind(|c: char| matches!(c, '.' | '?' | '!' | '\n'))
            .map(|p| p + before_trimmed[p..].chars().next().map_or(1, char::len_utf8))
            .unwrap_or(0);
        let keep_head = before_raw[..sent_start].trim_end_matches(' ');
        let last_sentence = before_raw[sent_start..].trim_start();
        let last_words = word_spans(last_sentence);

        let after_all = cur[cue_end..].trim_start_matches(|c: char| {
            matches!(c, ' ' | ',' | '.' | ';' | ':')
        });
        let clause_end = after_all
            .find(|c: char| matches!(c, '.' | '?' | '!' | '\n'))
            .map(|p| p + after_all[p..].chars().next().map_or(1, char::len_utf8))
            .unwrap_or(after_all.len());
        let after_clause = after_all[..clause_end].trim_end_matches(' ');
        let after_rest = &after_all[clause_end..];
        let after_words = word_spans(after_clause);

        let sem_sims = semantic.as_deref_mut().and_then(|sem| {
            let q = after_clause.trim_end_matches(|c: char| matches!(c, '.' | '?' | '!' | ',' | ';'));
            if q.is_empty() || last_words.is_empty() {
                return None;
            }
            let sem_start = last_words.len().saturating_sub(12);
            let candidates: Vec<String> = last_words[sem_start..]
                .iter()
                .map(|w| {
                    last_sentence[w.0..]
                        .trim_end_matches(|c: char| matches!(c, '.' | '?' | '!' | ',' | ';'))
                        .to_string()
                })
                .collect();
            let raw = match sem.similarities(q, &candidates) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("[semantic] inference warning: {e:#}");
                    return None;
                }
            };
            let mut full = vec![0.0_f32; sem_start];
            full.extend(raw);
            Some(full)
        });

        let (best_k, best_score) =
            find_best_splice(&last_words, &after_words, sem_sims.as_deref());
        let min_score = if is_soft {
            if sem_sims.is_some() { 3.5 } else { 3.0 }
        } else {
            2.0
        };
        if is_soft && best_score < min_score {
            search_from_word = cue_word_idx + 2;
            continue;
        }
        let splice_k = if best_score >= min_score { best_k } else { 0 };
        let splice_byte = if splice_k < last_words.len() {
            last_words[splice_k].0
        } else {
            last_sentence.len()
        };
        let kept_tail = last_sentence[..splice_byte].trim_end();

        // Preserve trailing '?' from replaced question clause if replacement ended with '.'.
        let replaced_ended_q = last_sentence.trim_end().ends_with('?');
        let mut adjusted_clause = after_clause.to_string();
        if splice_k > 0 && replaced_ended_q && adjusted_clause.ends_with('.') {
            adjusted_clause.pop();
            adjusted_clause.push('?');
        }

        // Match lowercase mid-sentence splice if replaced word started lowercase and kept_tail has no sentence break.
        if splice_k > 0 && !kept_tail.is_empty() && !kept_tail.ends_with(|c: char| matches!(c, '.' | '?' | '!' | '\n')) {
            let (_, rep_core, _) = split_token_edges(last_words[splice_k].2);
            let first_rep_lower = rep_core.chars().next().is_some_and(|c| c.is_ascii_lowercase());
            if first_rep_lower {
                let first_word_len = after_words.first().map(|w| w.2.len()).unwrap_or(0);
                let first_word = &adjusted_clause[..first_word_len.min(adjusted_clause.len())];
                let is_pronoun_i = first_word == "I" || first_word.starts_with("I'") || first_word.starts_with("I’");
                if !is_pronoun_i {
                    let mut chars = adjusted_clause.chars();
                    if let Some(first) = chars.next() {
                        if first.is_ascii_uppercase() {
                            adjusted_clause = format!("{}{}", first.to_ascii_lowercase(), chars.as_str());
                        }
                    }
                }
            }
        }

        let mut next = String::with_capacity(cur.len());
        next.push_str(keep_head);
        if !kept_tail.is_empty() {
            if !next.is_empty() && !next.ends_with('\n') {
                next.push(' ');
            }
            next.push_str(kept_tail);
        }
        if !adjusted_clause.is_empty() {
            if !next.is_empty() && !next.ends_with('\n') {
                next.push(' ');
            }
            let need_cap = next.is_empty()
                || next.ends_with('\n')
                || next.trim_end().ends_with(|c: char| matches!(c, '.' | '?' | '!'));
            let mut capped = !need_cap;
            for ch in adjusted_clause.chars() {
                if !capped && ch.is_ascii_lowercase() {
                    next.push(ch.to_ascii_uppercase());
                    capped = true;
                } else {
                    if ch.is_alphanumeric() {
                        capped = true;
                    }
                    next.push(ch);
                }
            }
        }
        next.push_str(after_rest);
        cur = next;
        search_from_word = 1;
    }
    cur
}

fn tokenize_words(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (i, line_part) in s.split('\n').enumerate() {
        if i > 0 {
            if let Some(last) = out.last_mut().filter(|p| p.as_str() == "\n") {
                last.push('\n');
            } else {
                out.push("\n".to_string());
            }
        }
        for w in line_part.split(' ').filter(|w| !w.is_empty()) {
            out.push(w.to_string());
        }
    }
    out
}

fn format_tokens(tokens: &[String], need_leading_space: bool) -> String {
    let mut out = String::new();
    for (idx, tok) in tokens.iter().enumerate() {
        let attaches = tok
            .chars()
            .next()
            .is_some_and(|c| c == '\n' || is_attaching_punct(c) || matches!(c, '\'' | '’' | ')'));
        if idx == 0 {
            if need_leading_space && !attaches {
                out.push(' ');
            }
        } else if !attaches && !out.ends_with('\n') {
            out.push(' ');
        }
        out.push_str(tok);
    }
    out
}

fn word_stem(w: &str) -> String {
    if w.starts_with('\n') {
        return w.to_string();
    }
    w.chars()
        .filter(|c| c.is_alphanumeric() || *c == '\'')
        .flat_map(char::to_lowercase)
        .collect()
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
    fn stream_diff_keeps_draft_in_pill_and_streams_locked_zero_backspaces() {
        let mut sd = StreamDiff::default();
        // First preview emits nothing to app or pill until words agree.
        assert_eq!(
            sd.step("Is this a fixed.", false),
            StreamStep {
                edit: None,
                draft: String::new(),
            }
        );
        // Second hop agrees on "Is this a" -> locks "Is this" into app and pill!
        assert_eq!(
            sd.step("Is this a fixed?", false),
            StreamStep {
                edit: Some(StreamEdit {
                    backspaces: 0,
                    append: "Is this".into(),
                }),
                draft: "Is this".into(),
            }
        );
        // Finalize flushes remaining words after locked prefix with zero backspaces.
        assert_eq!(
            sd.step("It's a fixed time interval?", true),
            StreamStep {
                edit: Some(StreamEdit {
                    backspaces: 0,
                    append: " a fixed time interval?".into(),
                }),
                draft: "Is this a fixed time interval?".into(),
            }
        );
        // Next window adds leading space only when finalized or locked.
        assert_eq!(
            sd.step("It’s", false),
            StreamStep {
                edit: None,
                draft: "Is this a fixed time interval?".into(),
            }
        );
        assert_eq!(
            sd.step("It's good.", true),
            StreamStep {
                edit: Some(StreamEdit {
                    backspaces: 0,
                    append: " It's good.".into(),
                }),
                draft: "Is this a fixed time interval? It's good.".into(),
            }
        );
        assert_eq!(
            sd.take_session_text(),
            "Is this a fixed time interval? It's good."
        );
    }

    #[test]
    fn stream_diff_preserves_words_when_locked_prefix_contracts() {
        let mut sd = StreamDiff::default();
        assert_eq!(sd.step("Okay so see what I am", false).edit, None);
        assert_eq!(
            sd.step("Okay so see what I am seeing", false).edit,
            Some(StreamEdit {
                backspaces: 0,
                append: "Okay so see what I".into(),
            })
        );
        // Locked prefix shrinks ("so" dropped) AND last locked word contracts ("I" -> "I'm"):
        // alignment must NOT skip "seeing"!
        assert_eq!(
            sd.step("Okay see what I'm seeing is good.", true),
            StreamStep {
                edit: Some(StreamEdit {
                    backspaces: 0,
                    append: " seeing is good.".into(),
                }),
                draft: "Okay so see what I seeing is good.".into(),
            }
        );
    }

    #[test]
    fn stream_diff_scratch_that_undoes_current_and_previous_windows() {
        let mut sd = StreamDiff::default();
        assert_eq!(
            sd.step("First line.", true),
            StreamStep {
                edit: Some(StreamEdit {
                    backspaces: 0,
                    append: "First line.".into(),
                }),
                draft: "First line.".into(),
            }
        );
        // Standalone "Scratch that." erases the previous committed window (11 chars) without flashing raw text.
        assert_eq!(
            sd.step("Scratch that.", false),
            StreamStep {
                edit: None,
                draft: "First line.".into(),
            }
        );
        assert_eq!(
            sd.step("Scratch that.", true),
            StreamStep {
                edit: Some(StreamEdit {
                    backspaces: 11,
                    append: String::new(),
                }),
                draft: String::new(),
            }
        );
        // Intra-window "scratch that" after locked words erases only that window's locked chars.
        assert_eq!(sd.step("Alpha beta gamma delta", false).edit, None);
        assert_eq!(
            sd.step("Alpha beta gamma epsilon", false),
            StreamStep {
                edit: Some(StreamEdit {
                    backspaces: 0,
                    append: "Alpha beta".into(),
                }),
                draft: "Alpha beta".into(),
            }
        );
        assert_eq!(
            sd.step("Alpha beta scratch that. Fresh start.", true),
            StreamStep {
                edit: Some(StreamEdit {
                    backspaces: 10,
                    append: "Fresh start.".into(),
                }),
                draft: "Fresh start.".into(),
            }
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

    #[test]
    fn sanitize_transcript_cleans_glitches_and_spoken_newlines() {
        assert_eq!(
            sanitize_transcript("  um ,  i  think   it 's  the the  best .  "),
            "I think it's the best."
        );
        assert_eq!(
            sanitize_transcript("hello, uh, world!next?yes.Done"),
            "Hello, world! Next? Yes. Done"
        );
        assert_eq!(
            sanitize_transcript("Пdon 't  drop  3.14 or 1,000 or foo.rs or that that ."),
            "Don't drop 3.14 or 1,000 or foo.rs or that that."
        );
        assert_eq!(sanitize_transcript("uh... , . -"), "");
        assert_eq!(sanitize_transcript("i'm 50 % sure"), "I'm 50% sure");
        assert_eq!(
            sanitize_transcript("hello world, new line, how are you?"),
            "Hello world\nHow are you?"
        );
        assert_eq!(
            sanitize_transcript("first paragraph. new paragraph. second paragraph."),
            "First paragraph.\n\nSecond paragraph."
        );
        assert_eq!(
            sanitize_transcript("this is a new line of code and the new line."),
            "This is a new line of code and the new line."
        );
        assert_eq!(sanitize_transcript("new line."), "\n");
    }

    #[test]
    fn stream_diff_attaches_punct_and_newlines_without_leading_space() {
        let mut sd = StreamDiff::default();
        assert_eq!(
            sd.step("Hello world", true),
            StreamStep {
                edit: Some(StreamEdit {
                    backspaces: 0,
                    append: "Hello world".into(),
                }),
                draft: "Hello world".into(),
            }
        );
        assert_eq!(
            sd.step("!", true),
            StreamStep {
                edit: Some(StreamEdit {
                    backspaces: 0,
                    append: "!".into(),
                }),
                draft: "Hello world!".into(),
            }
        );
        assert_eq!(
            sd.step("\nNext line.", true),
            StreamStep {
                edit: Some(StreamEdit {
                    backspaces: 0,
                    append: "\nNext line.".into(),
                }),
                draft: "Hello world!\nNext line.".into(),
            }
        );
    }

    #[test]
    fn self_correction_cues_drop_preceding_clause_only() {
        let mut sd = StreamDiff::default();
        assert_eq!(
            sd.step(
                "What I would like to know is how do you know me? And I would like to know how well do you study? No, wait, how nicely do you study.",
                true
            )
            .draft,
            "What I would like to know is how do you know me? And I would like to know how nicely do you study?"
        );
        assert_eq!(
            apply_self_corrections("Meet at 3, no, actually, meet at 4. Bring a laptop."),
            "Meet at 4. Bring a laptop."
        );
        assert_eq!(
            apply_self_corrections("Meet at 3, I mean, at 4."),
            "Meet at 4."
        );
        assert_eq!(
            apply_self_corrections("Use the blue button, wait, no, red button."),
            "Use the red button."
        );
        assert_eq!(
            apply_self_corrections("Okay, I'll call John, no, wait, Sarah."),
            "Okay, I'll call Sarah."
        );
        assert_eq!(
            apply_self_corrections("It's pretty cool, I mean, I like it."),
            "It's pretty cool, I mean, I like it."
        );
        assert_eq!(
            apply_self_corrections("Actually, no, I think that works."),
            "Actually, no, I think that works."
        );
        assert_eq!(
            apply_self_corrections("I have no wait time at all."),
            "I have no wait time at all."
        );
    }

    #[test]
    fn spoken_punctuation_commands() {
        assert_eq!(
            sanitize_transcript("Past five days question mark Oh well"),
            "Past five days? Oh well"
        );
        assert_eq!(
            sanitize_transcript("Past five days, Question mark? oh well."),
            "Past five days? Oh well."
        );
        assert_eq!(
            sanitize_transcript("That works exclamation mark really nice exclamation point"),
            "That works! Really nice!"
        );
        assert_eq!(
            sanitize_transcript("Notice the question mark in the sentence."),
            "Notice the question mark in the sentence."
        );
        assert_eq!(sanitize_transcript("Exclamation mark."), "!");
        assert_eq!(sanitize_transcript("Question mark."), "?");

        let mut sd = StreamDiff::default();
        assert_eq!(sd.step("That was awesome.", true).draft, "That was awesome.");
        let bang = sanitize_transcript("Exclamation mark.");
        assert_eq!(sd.step(&bang, true).draft, "That was awesome!");

        let mut sd2 = StreamDiff::default();
        assert_eq!(
            sd2.step("That was cool exclamation.", true).draft,
            "That was cool exclamation."
        );
        assert_eq!(sd2.step("Mark.", true).draft, "That was cool!");
    }

    #[test]
    fn semantic_self_correction_paraphrases() {
        let Some(mut sem) = crate::semantic::SemanticScorer::try_load() else {
            return;
        };
        assert_eq!(
            apply_self_corrections_with(
                "The app is really fast, no, actually, super quick.",
                Some(&mut sem),
            ),
            "The app is super quick."
        );
        assert_eq!(
            apply_self_corrections_with(
                "It's pretty cool, I mean, I like it.",
                Some(&mut sem),
            ),
            "It's pretty cool, I mean, I like it."
        );
    }
}
