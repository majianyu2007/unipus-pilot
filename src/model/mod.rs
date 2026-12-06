//! Shared domain model. No I/O.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Engine {
    /// Legacy explorer app (`course-v2`).
    CourseV2,
    /// ipublish reader (`course-v3`), unsupported for now.
    CourseV3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    SingleChoice,
    MultiChoice,
    ShortAnswer,
    Translation,
    Writing,
    Discussion,
    Sequence,
    BasicScoopContent,
    BasicScoopContentDropdown,
    FillblankScoopDropdown,
    MaterialBankedCloze,
    ReviseMistake,
    OralSentence,
    OralPersonalState,
    VideoDub,
    MultiFileUpload,
    ExitTicket,
    TextMatch,
    Evaluation,
    Preset,
    Unknown,
}

impl TaskKind {
    pub fn from_base(base: &str) -> Self {
        let base = base
            .strip_suffix("_objective")
            .or_else(|| base.strip_suffix("_subjective"))
            .unwrap_or(base);
        match base {
            "text-macth" | "text-match" | "text_match" => Self::TextMatch,
            "evaluation" | "slider" => Self::Evaluation,
            "fillblank-scoop" => Self::FillblankScoopDropdown,
            "vocabulary-learn-practice" | "rich_text_read" => Self::Preset,
            "single-choice" => Self::SingleChoice,
            "multichoice" => Self::MultiChoice,
            "short_answer" => Self::ShortAnswer,
            "translation" => Self::Translation,
            "writing" => Self::Writing,
            "discussion" => Self::Discussion,
            "sequence" => Self::Sequence,
            "basic-scoop-content" => Self::BasicScoopContent,
            "basic-scoop-content-dropdown" => Self::BasicScoopContentDropdown,
            "fillblank-scoop-dropdown" => Self::FillblankScoopDropdown,
            "material-banked-cloze" => Self::MaterialBankedCloze,
            "revise-mistake" => Self::ReviseMistake,
            "oral-sentence" => Self::OralSentence,
            "oral-personal-state" => Self::OralPersonalState,
            "video-dub" => Self::VideoDub,
            "multiFileUpload" | "multi-file-upload" => Self::MultiFileUpload,
            "exit-ticket" => Self::ExitTicket,
            "video-point-read" | "text-learn" | "vocabulary" | "rich-text-read" | "input"
            | "video-popup" => Self::Preset,
            _ => Self::Unknown,
        }
    }

    pub fn needs_media(self) -> bool {
        matches!(
            self,
            Self::OralSentence | Self::OralPersonalState | Self::VideoDub | Self::MultiFileUpload
        )
    }

    pub fn needs_ai(self) -> bool {
        matches!(
            self,
            Self::Discussion | Self::Writing | Self::OralPersonalState
        )
    }
}

pub fn engine_of(resource_id: &str) -> (Engine, bool) {
    if resource_id.contains("course-v3:") {
        (Engine::CourseV3, true)
    } else {
        (Engine::CourseV2, true)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Course {
    pub id: u64,
    pub name: String,
    pub class_id: String,
    pub curricula_id: String,
    pub resources: Vec<CourseResource>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CourseResource {
    pub id: u64,
    pub name: String,
    pub instance_id: String,
    pub resource_id: String,
    pub strategy_id: i64,
    pub required_points: u32,
    pub total_points: u32,
    pub engine: Engine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChapterStatus {
    Open,
    Expired,
    NotStarted,
    Locked,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub course_id: String,
    pub unit_id: String,
    pub name: String,
    pub kind: TaskKind,
    pub base: String,
    pub question_count: u32,
    pub external_node_id: String,
    pub required: bool,
    pub start_time: Option<i64>,
    pub end_time: Option<i64>,
    pub duration: u32,
    pub finished: bool,
    pub status: ChapterStatus,
    pub finish_progress: f64,
    pub score: f64,
}
