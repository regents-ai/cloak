//! A fixed, fictional Atlas 4 example. No access to the service, journal or network.
//! Both contracts end on January 31, 2027 (Eastern), use the same publisher and
//! differ only in whether an invitation counts. Times are seconds from local midnight.
const SENT: u32 = 9 * 3600 + 14 * 60;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Example {
    #[default]
    Public,
    Preview,
    AtLimit,
    Stale,
    LateReceipt,
    NoDepth,
    LastTrade,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Outcome {
    #[default]
    Missed,
    Released,
    Disputed,
    Void,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Comparison {
    DifferentRule,
    Unpriced(&'static str),
    Simulated(u8),
}

impl Example {
    pub const ALL: [(Self, &'static str); 7] = [
        (Self::Public, "Public release"),
        (Self::Preview, "Private preview"),
        (Self::AtLimit, "60s old"),
        (Self::Stale, "61s old"),
        (Self::LateReceipt, "Late arrival"),
        (Self::NoDepth, "No quantity"),
        (Self::LastTrade, "Last trade only"),
    ];

    pub fn compare(self) -> Comparison {
        // Every example uses an open fictional listing known at send time.
        let (observed, received, no_ask, quantity) = match self {
            Self::Preview => return Comparison::DifferentRule,
            Self::Public => (SENT - 14, SENT - 12, Some(41), 2),
            Self::AtLimit => (SENT - 60, SENT - 55, Some(41), 2),
            Self::Stale => (SENT - 61, SENT - 55, Some(41), 2),
            Self::LateReceipt => (SENT - 1, SENT + 1, Some(41), 2),
            Self::NoDepth => (SENT - 14, SENT - 12, Some(41), 0),
            Self::LastTrade => (SENT - 14, SENT - 12, None, 2),
        };
        if observed > received || received > SENT {
            return Comparison::Unpriced(
                "The quote arrived at 09:14:01, after the call. No backfill.",
            );
        }
        if SENT - observed > 60 {
            return Comparison::Unpriced("The price was 61 seconds old. The limit is 60 seconds.");
        }
        match no_ask {
            None => Comparison::Unpriced(
                "The last trade tells us nothing about the next available price.",
            ),
            Some(_) if quantity < 1 => {
                Comparison::Unpriced("There was no contract available at the quoted price.")
            }
            Some(cents) => Comparison::Simulated(cents),
        }
    }

    pub fn explanation(self) -> String {
        match self.compare() {
            Comparison::DifferentRule =>
                "Unmatched. This listing counts invitations. The forecast requires access for everyone.".into(),
            Comparison::Unpriced(reason) => format!("Public release matches. Unpriced. {reason}"),
            Comparison::Simulated(cents) => {
                let timing = if self == Self::AtLimit {
                    "Observed at 09:13:00 and received at 09:13:05. Exactly 60 seconds qualifies."
                } else {
                    "Observed at 09:13:46 and received at 09:13:48."
                };
                format!("Public release matches. {timing} Two available. Simulated one No at {cents}¢.")
            }
        }
    }

    pub fn settlement(self, outcome: Outcome) -> String {
        let comparison = self.compare();
        if comparison == Comparison::DifferentRule {
            return "Unmatched. The preview listing cannot score this call. No simulation.".into();
        }
        let correct = match outcome {
            Outcome::Missed => true,
            Outcome::Released => false,
            Outcome::Disputed => {
                return "Disputed. Excluded from accuracy. No final result.".into();
            }
            Outcome::Void => {
                return "Void. Excluded from accuracy. No simulated gain or loss.".into();
            }
        };
        let score = if correct {
            "1 of 1 correct"
        } else {
            "0 of 1 correct"
        };
        match comparison {
            Comparison::Simulated(ask) => {
                let gross = if correct { 100 } else { 0 } - i16::from(ask);
                format!("{score}. Simulated result {gross:+}¢ before fees and slippage.")
            }
            _ => format!("{score}. No usable price at the time, so no simulated gain or loss."),
        }
    }
}

/// Steps of the optional paper walkthrough, independent of the host UI.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    #[default]
    Forecast,
    Morning,
    Result,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub struct Replay {
    pub step: Step,
    pub example: Example,
    pub outcome: Outcome,
}

impl Replay {
    pub fn explanation(self) -> String {
        match self.step {
            Step::Forecast => format!("Jan 4, 09:14 Eastern · {}", self.example.explanation()),
            Step::Morning => format!(
                "Jan 5 · Invitations went out. Public access is still undecided. {}",
                self.example.explanation()
            ),
            Step::Result => format!("Feb 1 · {}", self.example.settlement(self.outcome)),
        }
    }

    pub fn choices(self) -> Vec<(&'static str, Self)> {
        match self.step {
            Step::Forecast => Example::ALL
                .into_iter()
                .map(|(example, label)| (label, Self { example, ..self }))
                .collect(),
            Step::Morning => vec![],
            Step::Result => [
                (Outcome::Missed, "Deadline missed"),
                (Outcome::Released, "Released on time"),
                (Outcome::Disputed, "Disputed"),
                (Outcome::Void, "Void"),
            ]
            .into_iter()
            .map(|(outcome, label)| (label, Self { outcome, ..self }))
            .collect(),
        }
    }

    pub fn next_step(self) -> Option<(&'static str, Self)> {
        match self.step {
            Step::Forecast => Some((
                "Next morning",
                Self {
                    step: Step::Morning,
                    ..self
                },
            )),
            Step::Morning => Some((
                "See the outcome",
                Self {
                    step: Step::Result,
                    ..self
                },
            )),
            Step::Result => None,
        }
    }
}
