use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Activity {
    Idle,
    Listening,
    Speaking,
    Thinking,
    Acting,
    Confirm,
    Done,
    Error,
    Stopped,
}

impl Activity {
    pub fn words(self) -> &'static str {
        match self {
            Self::Idle => "Ready",
            Self::Listening => "Listening",
            Self::Speaking => "Speaking",
            Self::Thinking => "Thinking",
            Self::Acting => "Working",
            Self::Confirm => "Waiting for you",
            Self::Done => "Done",
            Self::Error => "Something went wrong",
            Self::Stopped => "Stopped",
        }
    }

    pub fn busy(self) -> bool {
        matches!(
            self,
            Self::Listening | Self::Speaking | Self::Thinking | Self::Acting | Self::Confirm
        )
    }
}

pub fn png(activity: Activity) -> &'static [u8] {
    match activity {
        Activity::Idle | Activity::Done | Activity::Stopped => {
            include_bytes!("../icons/tray/idle.png")
        }
        Activity::Listening | Activity::Speaking => include_bytes!("../icons/tray/listening.png"),
        Activity::Thinking | Activity::Acting => include_bytes!("../icons/tray/acting.png"),
        Activity::Confirm => include_bytes!("../icons/tray/waiting.png"),
        Activity::Error => include_bytes!("../icons/tray/error.png"),
    }
}
