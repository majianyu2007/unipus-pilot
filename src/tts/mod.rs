//! Text-to-speech. Prefers `edge-tts`; falls back to macOS `say`.

use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result, anyhow};

pub struct Clip {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
    pub filename: String,
}

pub async fn synth(text: &str, voice: &str, rate: &str) -> Result<Clip> {
    let text = text.to_string();
    let voice = voice.to_string();
    let rate = rate.to_string();
    tokio::task::spawn_blocking(move || synth_blocking(&text, &voice, &rate))
        .await
        .context("tts task")?
}

fn synth_blocking(text: &str, voice: &str, rate: &str) -> Result<Clip> {
    let dir = tempfile::tempdir()?;
    let mp3: PathBuf = dir.path().join("clip.mp3");
    if let Ok(status) = Command::new("edge-tts")
        .args([
            "--voice",
            voice,
            "--rate",
            rate,
            "--text",
            text,
            "--write-media",
        ])
        .arg(&mp3)
        .status()
    {
        if status.success() {
            if let Ok(bytes) = std::fs::read(&mp3) {
                if !bytes.is_empty() {
                    return Ok(Clip {
                        bytes,
                        mime: "audio/mpeg",
                        filename: "tts.mp3".into(),
                    });
                }
            }
        }
    }

    if cfg!(target_os = "macos") {
        let aiff: PathBuf = dir.path().join("clip.aiff");
        let status = Command::new("say")
            .arg("-o")
            .arg(&aiff)
            .arg("-v")
            .arg(if voice.is_empty() { "Samantha" } else { voice })
            .arg(text)
            .status()
            .context("调用 say 失败")?;
        if !status.success() {
            return Err(anyhow!("say 合成失败"));
        }
        if Command::new("ffmpeg").arg("-version").output().is_ok() {
            let mp3: PathBuf = dir.path().join("say.mp3");
            let ok = Command::new("ffmpeg")
                .args(["-y", "-i"])
                .arg(&aiff)
                .args(["-codec:a", "libmp3lame", "-b:a", "64k"])
                .arg(&mp3)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            if ok {
                return Ok(Clip {
                    bytes: std::fs::read(&mp3)?,
                    mime: "audio/mpeg",
                    filename: "tts.mp3".into(),
                });
            }
        }
        return Ok(Clip {
            bytes: std::fs::read(&aiff)?,
            mime: "audio/aiff",
            filename: "tts.aiff".into(),
        });
    }
    Err(anyhow!("未找到 edge-tts，且非 macOS 无法回退 say"))
}
