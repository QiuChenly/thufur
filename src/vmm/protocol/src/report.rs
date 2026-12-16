//! The errors and warnings a machine reports for its log.
use serde::{Deserialize, Serialize};
use std::fmt;

/// The part of the machine a report comes from.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// The machine and its devices other than graphics.
    Vmm,
    /// The SVGA device.
    Graphics,
    /// The render backend.
    Backend,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Something works less well than it should, and the machine goes on.
    Warning,
    Error,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Report {
    pub source: Source,
    pub severity: Severity,
    /// One line that says what happened, by which repeats are counted.
    pub message: String,
    /// Whatever helps explain it, in any number of lines.
    pub detail: Option<String>,
    /// The occurrences this report stands for: more than one when repeats
    /// were counted since the last.
    pub count: u64,
}

/// The backend's report of a GPU command buffer that did not complete.
pub const GPU_COMMAND_FAILED: &str = "A GPU command buffer failed";
/// The SVGA device's report of a batch of its commands that failed.
pub const COMMAND_BATCH_FAILED: &str = "Command batch failed";

impl Report {
    /// Whether it leaves the guest's picture wrong, which a front end shows
    /// as the machine's display error: a GPU command buffer that did not
    /// complete, or a failed batch of the device's commands. Every other
    /// report, such as one rejected draw, belongs in the log alone.
    pub fn breaks_display(&self) -> bool {
        self.severity == Severity::Error
            && matches!(
                (self.source, self.message.as_str()),
                (Source::Backend, GPU_COMMAND_FAILED) | (Source::Graphics, COMMAND_BATCH_FAILED)
            )
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Vmm => "vmm",
            Self::Graphics => "graphics",
            Self::Backend => "backend",
        })
    }
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Warning => "warning",
            Self::Error => "error",
        })
    }
}

/// The report as a terminal shows it: `thufur: SOURCE SEVERITY: MESSAGE`,
/// then its detail.
impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "thufur: {} {}: {}",
            self.source, self.severity, self.message
        )?;
        if self.count > 1 {
            write!(f, " ({} times)", self.count)?;
        }
        if let Some(detail) = &self.detail {
            write!(f, "\n{detail}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_failed_gpu_work_breaks_the_display() {
        let report = |source, severity, message: &str| Report {
            source,
            severity,
            message: message.into(),
            detail: None,
            count: 1,
        };
        assert!(report(Source::Backend, Severity::Error, GPU_COMMAND_FAILED).breaks_display());
        assert!(report(Source::Graphics, Severity::Error, COMMAND_BATCH_FAILED).breaks_display());
        let draw = "Pipeline 70 of context 5 was not prepared";
        assert!(!report(Source::Backend, Severity::Error, draw).breaks_display());
        assert!(!report(Source::Backend, Severity::Warning, GPU_COMMAND_FAILED).breaks_display());
    }
}
