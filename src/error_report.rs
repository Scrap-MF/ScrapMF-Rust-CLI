//! Structured error reports: a consistent, multi-section rendering for
//! long-form diagnostic messages (session hints, keyring failures, etc.).
//!
//! Renders as:
//! ```text
//! <summary>
//!   context:
//!     <key> = <value>
//!   possible causes:
//!     - <cause>
//!   next steps:
//!     - <step>
//!   note: <note>
//! ```

#[derive(Debug, Clone, Default)]
pub struct ErrorReport {
    pub summary: String,
    pub context: Vec<(String, String)>,
    pub causes: Vec<String>,
    pub steps: Vec<String>,
    pub note: Option<String>,
}

impl ErrorReport {
    pub fn new(summary: impl Into<String>) -> Self {
        Self {
            summary: summary.into(),
            ..Default::default()
        }
    }

    pub fn context(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.context.push((key.into(), value.into()));
        self
    }

    pub fn cause(mut self, c: impl Into<String>) -> Self {
        self.causes.push(c.into());
        self
    }

    pub fn step(mut self, s: impl Into<String>) -> Self {
        self.steps.push(s.into());
        self
    }

    pub fn note(mut self, n: impl Into<String>) -> Self {
        self.note = Some(n.into());
        self
    }
}

impl std::fmt::Display for ErrorReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "{}", self.summary)?;
        if !self.context.is_empty() {
            writeln!(f, "  context:")?;
            for (k, v) in &self.context {
                writeln!(f, "    {k} = {v}")?;
            }
        }
        if !self.causes.is_empty() {
            writeln!(f, "  possible causes:")?;
            for c in &self.causes {
                writeln!(f, "    - {c}")?;
            }
        }
        if !self.steps.is_empty() {
            writeln!(f, "  next steps:")?;
            for s in &self.steps {
                writeln!(f, "    - {s}")?;
            }
        }
        if let Some(n) = &self.note {
            writeln!(f, "  note: {n}")?;
        }
        Ok(())
    }
}

impl ErrorReport {
    /// Serialize to a JSON value (for `--json` mode).
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "summary": self.summary,
            "context": self.context.iter().map(|(k,v)| serde_json::json!({"key": k, "value": v})).collect::<Vec<_>>(),
            "causes": self.causes,
            "steps": self.steps,
            "note": self.note,
        })
    }
}
