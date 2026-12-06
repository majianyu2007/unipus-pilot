//! API paths and JWT token generation. Path builders only; no I/O.

use base64::Engine as _;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::http::Http;

pub const JWT_SECRET: &str = "a824b379f126b8b7aa5e33dee83fb0a05aa7462c";
pub const AES_KEY_PREFIX: &str = "1a2b3c4d";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthTokenPayload {
    pub open_id: String,
    pub exp: i64,
}

fn b64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Build the `x-annotator-auth-token` for the given openId.
pub fn annotator_token(open_id: &str) -> String {
    let header = b64url(br#"{"typ":"JWT","alg":"HS256"}"#);
    let now = chrono::Utc::now().timestamp_millis();
    let payload_json = serde_json::json!({
        "open_id": open_id,
        "name": "",
        "email": "",
        "administrator": false,
        "exp": now + 31_536_000_000i64,
        "iss": "c4f772063dcfa98e9c50",
        "aud": "edx.unipus.cn",
    });
    let payload = b64url(payload_json.to_string().as_bytes());
    let signing = format!("{header}.{payload}");
    let mut mac = Hmac::<Sha256>::new_from_slice(JWT_SECRET.as_bytes()).expect("hmac key");
    mac.update(signing.as_bytes());
    let sig = b64url(&mac.finalize().into_bytes());
    format!("{signing}.{sig}")
}

pub fn sso_login(http: &Http) -> String {
    format!("{}/sso/0.1/sso/login", http.hosts().sso)
}

pub fn user_info(http: &Http) -> String {
    format!("{}/api/account/user/info", http.hosts().main)
}

pub fn course_list(http: &Http) -> String {
    format!(
        "{}/api/cmgt/course/getCourseListByStudent",
        http.hosts().main
    )
}

pub fn course_tree(http: &Http, course_instance_id: &str) -> String {
    format!(
        "{}/course/api/course/{course_instance_id}/default",
        http.hosts().content
    )
}

pub fn unit_progress(
    http: &Http,
    course_instance_id: &str,
    unit_id: &str,
    open_id: &str,
) -> String {
    format!(
        "{}/course/api/v2/course_progress/{course_instance_id}/{unit_id}/{open_id}/default",
        http.hosts().content
    )
}

pub fn content(http: &Http, course_instance_id: &str, task_id: &str, unit_id: &str) -> String {
    format!(
        "{}/course/api/v3/content/{course_instance_id}/{task_id}/default?unit={unit_id}",
        http.hosts().content
    )
}

pub fn answer(http: &Http, course_instance_id: &str, task_id: &str, unit_id: &str) -> String {
    format!(
        "{}/course/api/v3/answer/{course_instance_id}/{task_id}/default?unit={unit_id}",
        http.hosts().content
    )
}

pub fn submit(http: &Http) -> String {
    format!(
        "{}/course/api/v3/newExploration/submit",
        http.hosts().content
    )
}

pub fn user_module(http: &Http, course_instance_id: &str, task_id: &str, version: &str) -> String {
    format!(
        "{}/api/mobile/user_module/{course_instance_id}/{task_id}-{version}",
        http.hosts().content
    )
}

pub fn media_token(http: &Http) -> String {
    format!("{}/media/user_resource/cms/token", http.hosts().content)
}

pub fn media_fetch(http: &Http) -> String {
    format!("{}/media/user_resource/fetch", http.hosts().content)
}

pub fn voice_evaluation(http: &Http) -> String {
    format!("{}/course/api/v3/voiceEvaluation", http.hosts().content)
}

pub fn bbs_action(http: &Http, action: &str) -> String {
    format!("{}/{action}", http.hosts().bbs)
}

pub fn duration(http: &Http, course_id: &str, task_id: &str) -> String {
    format!(
        "{}/api/mobile/user_module/{course_id}/{task_id}/duration/",
        http.hosts().content
    )
}

pub fn ipublish_token(http: &Http) -> String {
    format!("{}/course/api/v3/ipublish/token", http.hosts().content)
}

pub fn course_progress(http: &Http, course_instance_id: &str, open_id: &str) -> String {
    format!(
        "{}/course/api/v2/course_progress/{course_instance_id}/{open_id}/default",
        http.hosts().content
    )
}

pub fn overview(http: &Http) -> String {
    format!(
        "{}/api/tla/learningDetail/studyRecord/totalAndUnitSituation",
        http.hosts().bbs
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_has_three_parts() {
        let t = annotator_token("abc");
        assert_eq!(t.split('.').count(), 3);
        let payload = t.split('.').nth(1).unwrap();
        let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload)
            .unwrap();
        assert!(String::from_utf8_lossy(&raw).contains("\"open_id\":\"abc\""));
    }

    #[tokio::test]
    async fn paths_are_joined_once() {
        let http = crate::http::Http::new(&Default::default(), None, &Default::default()).unwrap();
        let p = answer(&http, "cid", "task", "unit");
        assert!(p.starts_with("https://ucontent.unipus.cn/course/api/v3/answer/cid/task"));
        assert!(!p.ends_with("//"));
    }
}
