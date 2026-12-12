use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::borrow::Cow;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
pub struct ProcessInstanceKey {
    pub pid: u32,
    pub creation_time_100ns: u64,
}

pub const WARNING_PERCENT: u8 = 70;
pub const DANGER_PERCENT: u8 = 90;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PressureLevel {
    Normal,
    Elevated,
    High,
}

impl PressureLevel {
    pub fn from_percent(pct: u8) -> Self {
        if pct >= DANGER_PERCENT {
            Self::High
        } else if pct >= WARNING_PERCENT {
            Self::Elevated
        } else {
            Self::Normal
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SystemMemorySnapshot {
    pub physical_total_bytes: u64,
    pub physical_available_bytes: u64,
}

impl SystemMemorySnapshot {
    pub fn physical_used_bytes(&self) -> u64 {
        self.physical_total_bytes
            .saturating_sub(self.physical_available_bytes)
    }

    pub fn physical_used_pct(&self) -> u8 {
        if self.physical_total_bytes == 0 {
            return 0;
        }
        let ratio = (self.physical_used_bytes() as f64 / self.physical_total_bytes as f64) * 100.0;
        ratio.round().clamp(0.0, 100.0) as u8
    }

    pub fn pressure(&self) -> PressureLevel {
        PressureLevel::from_percent(self.physical_used_pct())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessSnapshot {
    pub key: ProcessInstanceKey,
    pub name: Arc<str>,
    pub working_set_bytes: u64,
    pub uses_shared_ws_fallback: bool,
    pub can_end: bool,
}

#[derive(Deserialize, Serialize)]
struct ProcessRow<'a>(u32, u64, #[serde(borrow)] Cow<'a, str>, u64, bool, bool);

impl Serialize for ProcessSnapshot {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        ProcessRow(
            self.key.pid,
            self.key.creation_time_100ns,
            Cow::Borrowed(&self.name),
            self.working_set_bytes,
            self.uses_shared_ws_fallback,
            self.can_end,
        ).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ProcessSnapshot {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let ProcessRow(pid, creation_time_100ns, name, working_set_bytes, uses_shared_ws_fallback, can_end) =
            ProcessRow::deserialize(deserializer)?;
        Ok(Self {
            key: ProcessInstanceKey { pid, creation_time_100ns },
            name: Arc::from(name.as_ref()),
            working_set_bytes,
            uses_shared_ws_fallback,
            can_end,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemCleanOutcome {
    Completed,
    Partial,
    LaunchFailed,
    MissingPrivilege,
    StillRunning,
    Failed,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DashboardSnapshot {
    pub system: SystemMemorySnapshot,
    pub system_sample_ok: bool,
    pub processes: Arc<Vec<ProcessSnapshot>>,
    pub process_sample_ok: bool,
}

pub fn format_bytes(bytes: u64) -> String {
    format_memory(bytes, "")
}

pub fn format_signed_bytes(delta: i64) -> String {
    let sign = if delta >= 0 { "+" } else { "-" };
    format_memory(delta.unsigned_abs(), sign)
}

fn format_memory(bytes: u64, sign: &str) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let bytes = bytes as f64;
    if bytes >= GIB {
        let gib = bytes / GIB;
        let whole = gib as u64;
        let hundredths = ((gib - whole as f64) * 100.0).round_ties_even() as u64;
        return format!("{sign}{}.{:02} GB", whole + hundredths / 100, hundredths % 100);
    }
    let (divisor, unit) = if bytes >= MIB {
        (MIB, "MB")
    } else if bytes >= KIB || !sign.is_empty() {
        (KIB, "KB")
    } else {
        (1.0, "B")
    };
    let amount = (bytes / divisor).round_ties_even() as u64;
    format!("{sign}{amount} {unit}")
}
