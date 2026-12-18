//! The solving services Haul knows: their address and the task type each captcha kind becomes.
//! All speak the `createTask` / `getTaskResult` protocol, but they name the task types
//! differently (`AntiTurnstileTaskProxyLess` at CapSolver, `TurnstileTaskProxyless` elsewhere)
//! and do not all solve every kind. Checked against the services' API docs on 2026-12-18.

use serde::Serialize;

/// One service.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preset {
    /// `2captcha`, `capsolver`, `anticaptcha`, `ohmycaptcha`, `custom`.
    pub id: &'static str,
    /// The service's API address; `None`: the user enters it (self-hosted, custom).
    pub base: Option<&'static str>,
    #[serde(skip)]
    pub turnstile: Option<&'static str>,
    #[serde(skip)]
    pub recaptcha: Option<&'static str>,
    #[serde(skip)]
    pub recaptcha_enterprise: Option<&'static str>,
    #[serde(skip)]
    pub hcaptcha: Option<&'static str>,
    #[serde(skip)]
    pub image: Option<&'static str>,
    /// Whether `getBalance` tells something (OhMyCaptcha answers a fixed number).
    pub balance: bool,
    /// Where a wrong image answer is reported, relative to the base (2Captcha's
    /// `reportIncorrect`: the money for it comes back and the worker is rated).
    #[serde(skip)]
    pub report_incorrect: Option<&'static str>,
    /// The captcha kinds this service solves.
    pub kinds: &'static [&'static str],
}

pub const PRESETS: &[Preset] = &[
    // https://2captcha.com/api-docs: no hCaptcha in the v2 API docs.
    Preset {
        id: "2captcha",
        base: Some("https://api.2captcha.com"),
        turnstile: Some("TurnstileTaskProxyless"),
        recaptcha: Some("RecaptchaV2TaskProxyless"),
        recaptcha_enterprise: Some("RecaptchaV2EnterpriseTaskProxyless"),
        hcaptcha: None,
        image: Some("ImageToTextTask"),
        balance: true,
        report_incorrect: Some("/reportIncorrect"),
        kinds: &["turnstile", "recaptcha", "image"],
    },
    // https://docs.capsolver.com/en/guide/api-createtask/: image answers come straight from
    // createTask; no hCaptcha.
    Preset {
        id: "capsolver",
        base: Some("https://api.capsolver.com"),
        turnstile: Some("AntiTurnstileTaskProxyLess"),
        recaptcha: Some("ReCaptchaV2TaskProxyLess"),
        recaptcha_enterprise: Some("ReCaptchaV2EnterpriseTaskProxyLess"),
        hcaptcha: None,
        image: Some("ImageToTextTask"),
        balance: true,
        report_incorrect: None,
        kinds: &["turnstile", "recaptcha", "image"],
    },
    // https://anti-captcha.com/apidoc
    Preset {
        id: "anticaptcha",
        base: Some("https://api.anti-captcha.com"),
        turnstile: Some("TurnstileTaskProxyless"),
        recaptcha: Some("RecaptchaV2TaskProxyless"),
        recaptcha_enterprise: Some("RecaptchaV2EnterpriseTaskProxyless"),
        hcaptcha: None,
        image: Some("ImageToTextTask"),
        balance: true,
        report_incorrect: None,
        kinds: &["turnstile", "recaptcha", "image"],
    },
    // Self-hosted, https://shenhao-stu.github.io/ohmycaptcha/api-reference/. Its ImageToTextTask
    // answers a JSON description in `solution.text`, not the plain text a hoster wants, so image
    // captchas stay with the person; its getBalance is a fixed number.
    Preset {
        id: "ohmycaptcha",
        base: None,
        turnstile: Some("TurnstileTaskProxyless"),
        recaptcha: Some("RecaptchaV2TaskProxyless"),
        recaptcha_enterprise: Some("RecaptchaV2EnterpriseTaskProxyless"),
        hcaptcha: Some("HCaptchaTaskProxyless"),
        image: None,
        balance: false,
        report_incorrect: None,
        kinds: &["turnstile", "recaptcha", "hcaptcha"],
    },
    // Any other service with the same protocol (CapMonster Cloud, YesCaptcha, …): the common names.
    Preset {
        id: "custom",
        base: None,
        turnstile: Some("TurnstileTaskProxyless"),
        recaptcha: Some("RecaptchaV2TaskProxyless"),
        recaptcha_enterprise: Some("RecaptchaV2EnterpriseTaskProxyless"),
        hcaptcha: Some("HCaptchaTaskProxyless"),
        image: Some("ImageToTextTask"),
        balance: true,
        report_incorrect: None,
        kinds: &["turnstile", "recaptcha", "hcaptcha", "image"],
    },
];

pub fn preset(id: &str) -> Option<&'static Preset> {
    PRESETS
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(id.trim()))
}

impl Preset {
    /// The task for a captcha, or `None` when this service does not solve that kind.
    pub fn task(
        &self,
        req: &crate::captcha::CaptchaRequest,
        kind: &str,
    ) -> Option<serde_json::Value> {
        let token = |ty: Option<&str>| {
            ty.map(|ty| {
                serde_json::json!({
                    "type": ty,
                    "websiteURL": req.page_url,
                    "websiteKey": req.site_key.trim(),
                })
            })
        };
        match kind {
            "turnstile" => token(self.turnstile),
            "recaptcha" if req.enterprise => token(self.recaptcha_enterprise),
            "recaptcha" => token(self.recaptcha),
            "hcaptcha" => token(self.hcaptcha),
            "image" => {
                // Plain base64 without the `data:` prefix: CapSolver and Anti-Captcha take
                // nothing else, 2Captcha takes both.
                let body = req.image.as_deref()?.split_once(";base64,")?.1;
                Some(serde_json::json!({
                    "type": self.image?,
                    "body": body,
                    "websiteURL": req.page_url,
                }))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(kind: &str) -> crate::captcha::CaptchaRequest {
        serde_json::from_value(serde_json::json!({
            "kind": kind, "siteKey": " 0xKEY ", "pageUrl": "https://ex.am/ple",
        }))
        .unwrap()
    }

    #[test]
    fn task_names_per_service() {
        let capsolver = preset("CapSolver").unwrap();
        assert_eq!(
            capsolver.task(&req("turnstile"), "turnstile").unwrap(),
            serde_json::json!({
                "type": "AntiTurnstileTaskProxyLess",
                "websiteURL": "https://ex.am/ple",
                "websiteKey": "0xKEY",
            })
        );
        let mut enterprise = req("recaptcha");
        enterprise.enterprise = true;
        assert_eq!(
            preset("2captcha")
                .unwrap()
                .task(&enterprise, "recaptcha")
                .unwrap()["type"],
            "RecaptchaV2EnterpriseTaskProxyless"
        );
        assert!(capsolver.task(&req("hcaptcha"), "hcaptcha").is_none());
        assert_eq!(
            preset("ohmycaptcha")
                .unwrap()
                .task(&req("hcaptcha"), "hcaptcha")
                .unwrap()["type"],
            "HCaptchaTaskProxyless"
        );
        assert!(preset("nope").is_none());
    }

    #[test]
    fn image_body_is_plain_base64() {
        let mut image = req("image");
        image.image = Some("data:image/png;base64,iVBORw0KGgo=".into());
        let task = preset("anticaptcha")
            .unwrap()
            .task(&image, "image")
            .unwrap();
        assert_eq!(task["body"], "iVBORw0KGgo=");
        assert!(preset("ohmycaptcha")
            .unwrap()
            .task(&image, "image")
            .is_none());
        image.image = None;
        assert!(preset("2captcha").unwrap().task(&image, "image").is_none());
    }
}
