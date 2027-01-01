use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SkillFile {
    pub node:       NodeSection,
    pub capability: CapabilitySection,
    pub skill:      SkillSection,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NodeSection {
    #[serde(default = "default_bind_address")]
    pub bind_address:    String,
    /// The address the others reach this node at, required where `bind_address` is `0.0.0.0` or `::`
    /// (`GossipConfig::advertise_address`).
    pub advertise_address: Option<String>,
    pub bind_port:       u16,
    #[serde(default)]
    pub bootstrap_peers: Vec<String>,
    pub http_port:       Option<u16>,
    pub persistence:     Option<PersistenceSection>,
    pub tls:             Option<TlsSection>,
    /// A mesh beyond this host without `[node.tls]` is refused at the start unless this says it is meant
    /// (`GossipConfig::allow_plaintext_mesh`).
    #[serde(default)]
    pub allow_plaintext_mesh: bool,
}

fn default_bind_address() -> String { "127.0.0.1".into() }

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PersistenceSection {
    pub base_path:   String,
    #[serde(default)]
    pub sync_flush:  bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TlsSection {
    pub auto_cert_dir: Option<String>,
    pub cert_pem:      Option<String>,
    pub key_pem:       Option<String>,
    pub ca_cert_pem:   Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CapabilitySection {
    pub ns:          String,
    pub name:        String,
    pub description: Option<String>,
    /// Capability advertisement refresh interval. Entries age out after 3× this value.
    #[serde(default = "default_ttl_secs")]
    pub ttl_secs:    u64,
    pub input:       Option<serde_json::Value>,
    pub output:      Option<serde_json::Value>,
    pub policy:      Option<PolicySection>,
    pub platform:    Option<PlatformSection>,
}

fn default_ttl_secs() -> u64 { 60 }

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PolicySection {
    pub max_concurrent:     Option<usize>,
    #[serde(default)]
    pub authorized_callers: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PlatformSection {
    #[serde(default)]
    pub requires: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SkillSection {
    pub prompt: String,
    #[serde(default)]
    pub tools:  Vec<String>,
    pub llm:    LlmSection,
    #[cfg_attr(not(feature = "otel"), allow(dead_code))]
    pub otel:   Option<OtelSection>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct LlmSection {
    pub endpoint:    String,
    pub model:       String,
    pub api_key:     Option<String>,
    pub max_tokens:  Option<u32>,
    #[serde(default = "default_temperature")]
    pub temperature: f32,
}

fn default_temperature() -> f32 { 0.7 }

#[cfg_attr(not(feature = "otel"), allow(dead_code))]
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct OtelSection {
    pub endpoint:     String,
    pub service_name: String,
}

impl SkillFile {
    pub(crate) fn load(path: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let text = std::fs::read_to_string(path)?;
        let sf: SkillFile = toml::from_str(&text)?;
        sf.validate()?;
        Ok(sf)
    }

    fn validate(&self) -> Result<(), Box<dyn std::error::Error>> {
        if self.node.bind_port == 0 {
            return Err("node.bind_port must be non-zero".into());
        }
        if self.capability.ns.is_empty() || self.capability.name.is_empty() {
            return Err("capability.ns and capability.name must not be empty".into());
        }
        // ER48: omitted is no limit; 0 would refuse every call, and past MAX_PERMITS tokio's semaphore panics.
        if let Some(n) = self.capability.policy.as_ref().and_then(|p| p.max_concurrent) {
            if n == 0 {
                return Err("capability.policy.max_concurrent must be at least 1 (omit it for no limit)".into());
            }
            if n > tokio::sync::Semaphore::MAX_PERMITS {
                return Err(format!(
                    "capability.policy.max_concurrent = {n} is above the most this runner can hold ({}); omit it for no limit",
                    tokio::sync::Semaphore::MAX_PERMITS
                ).into());
            }
        }
        // The provider's check is in the `compliance` build alone; without it the list would be advertised and any member's call run.
        #[cfg(not(feature = "compliance"))]
        if self.capability.policy.as_ref().is_some_and(|p| !p.authorized_callers.is_empty()) {
            return Err("capability.policy.authorized_callers is enforced only in a build with the `compliance` feature; this build \
                        would advertise the list and run the skill for any caller. Build with `--features compliance`, or remove the \
                        list".into());
        }
        if self.skill.llm.endpoint.is_empty() {
            return Err("skill.llm.endpoint must not be empty".into());
        }
        if self.skill.llm.model.is_empty() {
            return Err("skill.llm.model must not be empty".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL: &str = r#"
[node]
bind_port = 7947
bootstrap_peers = ["127.0.0.1:7946"]

[capability]
ns   = "llm"
name = "chat"

[capability.input]
type = "object"
[capability.input.properties]
message = { type = "string" }

[capability.output]
type = "object"
[capability.output.properties]
reply = { type = "string" }

[skill]
prompt = "You are a helpful assistant."

[skill.llm]
endpoint = "http://localhost:11434/v1"
model    = "llama3.2"
"#;

    #[test]
    fn parse_minimal() {
        let sf: SkillFile = toml::from_str(MINIMAL).expect("parse failed");
        assert_eq!(sf.capability.ns, "llm");
        assert_eq!(sf.capability.name, "chat");
        assert_eq!(sf.node.bind_port, 7947);
        assert_eq!(sf.skill.llm.model, "llama3.2");
        assert!(sf.capability.policy.is_none());
        assert!(sf.skill.otel.is_none());
    }

    const FULL: &str = r#"
[node]
bind_address    = "0.0.0.0"
bind_port       = 7948
bootstrap_peers = ["10.0.0.1:7946", "10.0.0.2:7946"]
http_port       = 9000

[node.persistence]
base_path  = "/tmp/skill-data"
sync_flush = true

[capability]
ns          = "dev"
name        = "code-review"
description = "Reviews PR diffs"
ttl_secs    = 300

[capability.input]
type = "object"
[capability.input.properties]
pr_number = { type = "integer" }

[capability.output]
type = "object"
[capability.output.properties]
summary = { type = "string" }

[capability.policy]
max_concurrent     = 2
authorized_callers = ["orchestrator", "planner"]

[capability.platform]
requires = ["gpu"]

[skill]
prompt = "Review the PR."
tools  = ["gh", "read_file"]

[skill.llm]
endpoint    = "http://localhost:11434/v1"
model       = "llama3.2"
api_key     = "sk-test"
max_tokens  = 4096
temperature = 0.3

[skill.otel]
endpoint     = "http://localhost:4317"
service_name = "code-review-skill"
"#;

    #[test]
    fn parse_full() {
        let sf: SkillFile = toml::from_str(FULL).expect("parse failed");
        assert_eq!(sf.node.bind_address, "0.0.0.0");
        assert_eq!(sf.node.http_port, Some(9000));
        assert!(sf.node.persistence.is_some());

        let policy = sf.capability.policy.as_ref().unwrap();
        assert_eq!(policy.max_concurrent, Some(2));
        assert_eq!(policy.authorized_callers, vec!["orchestrator", "planner"]);

        let platform = sf.capability.platform.as_ref().unwrap();
        assert_eq!(platform.requires, vec!["gpu"]);

        assert_eq!(sf.skill.tools, vec!["gh", "read_file"]);
        assert_eq!(sf.skill.llm.temperature, 0.3);
        assert_eq!(sf.skill.llm.max_tokens, Some(4096));
        assert!(sf.skill.otel.is_some());
    }

    #[test]
    fn validate_rejects_zero_port() {
        let mut sf: SkillFile = toml::from_str(MINIMAL).unwrap();
        sf.node.bind_port = 0;
        assert!(sf.validate().is_err());
    }

    /// ER48 (engineering review R28): `max_concurrent = 0` (a skill that refuses every call) and a value past what the
    /// limit can hold are refused when the manifest loads, by name — before the node starts or the skill is
    /// advertised. Seen failing first: both passed `validate`, and the second panicked later, after advertising.
    #[test]
    fn validate_refuses_a_max_concurrent_of_zero_or_past_the_limit() {
        // MAX_PERMITS (2^61 - 1 on a 64-bit target) fits TOML's i64, so one past it reaches `validate`.
        for bad in [0, tokio::sync::Semaphore::MAX_PERMITS + 1] {
            let text = format!("{MINIMAL}\n[capability.policy]\nmax_concurrent = {bad}\n");
            let sf: SkillFile = toml::from_str(&text).expect("parses");
            let err = sf.validate().expect_err(&format!("max_concurrent = {bad} is refused")).to_string();
            assert!(err.contains("capability.policy.max_concurrent"), "the refusal names the field: {err}");
        }
        for good in [1, 4, tokio::sync::Semaphore::MAX_PERMITS] {
            let text = format!("{MINIMAL}\n[capability.policy]\nmax_concurrent = {good}\n");
            let sf: SkillFile = toml::from_str(&text).expect("parses");
            sf.validate().unwrap_or_else(|e| panic!("max_concurrent = {good} is accepted: {e}"));
        }
        let sf: SkillFile = toml::from_str(MINIMAL).expect("parses");
        sf.validate().expect("an omitted max_concurrent is accepted: no limit");
    }

    /// **A list of callers that this build cannot enforce is refused**, and in a build that can it is taken; an empty list is no list. Seen failing
    /// first: a build without `compliance` loaded it and ran the skill for anybody.
    #[test]
    fn a_list_of_callers_is_enforced_or_refused() {
        let with = |list: &str| toml::from_str::<SkillFile>(&format!("{MINIMAL}\n[capability.policy]\nauthorized_callers = {list}\n")).unwrap().validate();
        with("[]").expect("an empty list is no list");
        let listed = with("[\"orchestrator\"]");
        #[cfg(feature = "compliance")]
        listed.expect("this build enforces it");
        #[cfg(not(feature = "compliance"))]
        {
            let e = listed.expect_err("this build does not enforce it").to_string();
            assert!(e.contains("authorized_callers"), "{e}");
        }
    }

    /// **A key that the runner does not know is refused**, in every table: a misspelt list of callers would leave the skill open to all. Seen failing
    /// first: it was read and ignored.
    #[test]
    fn an_unknown_key_is_refused() {
        for (table, line) in [("[capability.policy]", "authorised_callers = [\"orchestrator\"]"), ("[node.tls]", "ca_cert = \"ca.pem\"")] {
            let e = toml::from_str::<SkillFile>(&format!("{MINIMAL}\n{table}\n{line}\n")).expect_err(line).to_string();
            assert!(e.contains(line.split(' ').next().unwrap()), "{e}");
        }
        assert!(toml::from_str::<SkillFile>(&MINIMAL.replace("[capability]\n", "gateway_auth_token = \"s\"\n\n[capability]\n")).is_err());
    }

    #[test]
    fn default_temperature_applied() {
        let sf: SkillFile = toml::from_str(MINIMAL).unwrap();
        assert!((sf.skill.llm.temperature - 0.7).abs() < f32::EPSILON);
    }

    #[test]
    fn default_ttl_applied() {
        let sf: SkillFile = toml::from_str(MINIMAL).unwrap();
        assert_eq!(sf.capability.ttl_secs, 60);
    }
}
