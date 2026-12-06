//! Media publishing (qiniu token → upload → `media/user_resource/fetch`).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaRef {
    /// Permanent `course.media.unipus.cn` URL.
    pub url: String,
    pub mime: String,
    pub bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TtsConfig {
    pub provider: String,
    pub voice: String,
    pub rate: String,
    pub max_secs: u32,
}

impl Default for TtsConfig {
    fn default() -> Self {
        Self {
            provider: "edge".into(),
            voice: "en-US-AriaNeural".into(),
            rate: "+0%".into(),
            max_secs: 25,
        }
    }
}
