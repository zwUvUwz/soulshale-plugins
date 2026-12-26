//! Tick-driven `%animation:<name>%` frame engine matching `TAB 6.3.0`'s `animations.yml`.

use std::collections::HashMap;

use crate::config::AnimationDef;

/// Maximum recursive animation expansion depth (guards against cyclic `%animation:a%` -> `%animation:a%`).
const MAX_ANIMATION_DEPTH: usize = 4;

/// Evaluates animation frames deterministically from a monotonic millisecond clock.
#[derive(Clone, Debug, Default)]
pub struct AnimationEngine {
    animations: HashMap<String, AnimationDef>,
    ci_index: HashMap<String, String>,
}

impl AnimationEngine {
    /// Builds an engine from parsed `animations.yml` definitions.
    pub fn new(animations: HashMap<String, AnimationDef>) -> Self {
        let mut ci_index = HashMap::with_capacity(animations.len());
        for key in animations.keys() {
            ci_index.insert(key.to_ascii_lowercase(), key.clone());
        }
        Self {
            animations,
            ci_index,
        }
    }

    /// Number of loaded animations.
    pub fn len(&self) -> usize {
        self.animations.len()
    }

    /// Whether no animations are loaded.
    pub fn is_empty(&self) -> bool {
        self.animations.is_empty()
    }

    /// Returns the active frame index and text for animation `name` at timestamp `now_ms`.
    pub fn frame_at(&self, name: &str, now_ms: u64) -> Option<(usize, &str)> {
        let def = self.animations.get(name).or_else(|| {
            let lower = name.to_ascii_lowercase();
            let canonical = self.ci_index.get(&lower)?;
            self.animations.get(canonical)
        })?;
        if def.texts.is_empty() {
            return None;
        }
        let interval = def.change_interval_ms.max(50);
        let idx = usize::try_from((now_ms / interval) % (def.texts.len() as u64)).unwrap_or(0);
        def.texts.get(idx).map(|s| (idx, s.as_str()))
    }

    /// Expands all `%animation:<name>%` tokens in `input` at timestamp `now_ms`.
    pub fn expand(&self, input: &str, now_ms: u64) -> String {
        if self.animations.is_empty() || !input.contains("%animation:") {
            return input.to_owned();
        }
        let mut current = input.to_owned();
        for _ in 0..MAX_ANIMATION_DEPTH {
            if !current.contains("%animation:") {
                break;
            }
            let (next, changed) = self.expand_once(&current, now_ms);
            current = next;
            if !changed {
                break;
            }
        }
        current
    }

    fn expand_once(&self, input: &str, now_ms: u64) -> (String, bool) {
        let mut out = String::with_capacity(input.len());
        let mut rest = input;
        let mut changed = false;

        while let Some(start) = rest.find("%animation:") {
            out.push_str(&rest[..start]);
            let after_prefix = &rest[start + "%animation:".len()..];
            if let Some(end) = after_prefix.find('%') {
                let name = &after_prefix[..end];
                if let Some((_, frame)) = self.frame_at(name, now_ms) {
                    out.push_str(frame);
                    changed = true;
                } else {
                    out.push_str(&rest[start..start + "%animation:".len() + end + 1]);
                }
                rest = &after_prefix[end + 1..];
            } else {
                out.push_str(&rest[start..]);
                return (out, changed);
            }
        }

        out.push_str(rest);
        (out, changed)
    }
}
