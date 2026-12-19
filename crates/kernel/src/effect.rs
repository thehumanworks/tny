use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Ready,
    Sent,
    Done,
    Skipped,
    Unknown,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Dispatch,
    Receive,
    Interrupt,
}

impl Phase {
    pub fn next(self, action: Action) -> Result<Self> {
        use Action::*;
        use Phase::*;
        Ok(match (self, action) {
            (Ready, Dispatch) => Sent,
            (Sent, Receive) => Done,
            (Ready, Interrupt) => Skipped,
            (Sent, Interrupt) => Unknown,
            _ => bail!("invalid terminal transition {self:?} + {action:?}"),
        })
    }
    pub fn settled(self) -> bool {
        matches!(self, Self::Done | Self::Skipped | Self::Unknown)
    }
}
