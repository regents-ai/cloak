//! Voiced, named button presses. Only a final utterance supplies actions. Screen text is data.
//! The caller supplies the current visible controls again after each press or correction.

use std::collections::VecDeque;

#[derive(Debug, PartialEq, Eq)]
pub enum Direction {
    Stop,
    Cancel,
    Clarify,
    Press(Buttons),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Buttons(VecDeque<String>);

#[derive(Debug, PartialEq, Eq)]
pub enum Match {
    Waiting,
    Ambiguous,
    Manual,
    Found(usize),
}

fn normalized(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn target(clause: &str) -> Option<String> {
    let mut words = clause.trim_matches([' ', ',', '.', '!', '?']);
    for prefix in [
        "actually ",
        "instead ",
        "go ahead ",
        "can you ",
        "could you ",
        "please ",
        "first ",
    ] {
        words = words.strip_prefix(prefix).unwrap_or(words);
    }
    let label = if words.starts_with("load ") {
        words
    } else {
        [
            "click ",
            "press ",
            "open ",
            "choose ",
            "select ",
            "change that to ",
        ]
        .into_iter()
        .find_map(|verb| words.strip_prefix(verb))?
    };
    (!label.is_empty()).then(|| label.to_owned())
}

// Prefer a literal button name. Only try the conversational phrasing if
// there is no literal match, even when the literal match is disabled.
fn without_fillers(label: &str) -> String {
    let mut words = label;
    for suffix in [
        " please",
        " for me",
        " instead",
        " when it is ready",
        " when it's ready",
    ] {
        words = words.strip_suffix(suffix).unwrap_or(words);
    }
    if let Some(rest) = words.strip_prefix("load the ") {
        return format!("load {rest}");
    }
    words.strip_prefix("the ").unwrap_or(words).to_owned()
}

// Remember only the kind of item. The name and position must come from the current window.
fn category(label: &str) -> Option<&'static str> {
    let noun = label.split_whitespace().last()?;
    ["document", "note", "tab", "folder", "file", "card", "page"]
        .into_iter()
        .find(|word| *word == noun)
}

fn ordinal(label: &str) -> Option<(usize, &'static str)> {
    let (n, noun) = label.split_once(' ')?;
    let category = category(noun).filter(|kind| *kind == noun)?;
    let index = match n {
        "1st" | "first" => 0,
        "2nd" | "second" => 1,
        "3rd" | "third" => 2,
        "4th" | "fourth" => 3,
        _ => return None,
    };
    Some((index, category))
}

impl Direction {
    pub fn spoken(input: &str) -> Self {
        Self::corrected(input, None)
    }

    pub fn corrected(input: &str, previous: Option<&str>) -> Self {
        let text = normalized(input);
        let words = text.trim_matches([' ', ',', '.', '!', '?']);
        // Dictation can join two short sentences before the pause. A stop in
        // either sentence ends the session, even if it follows a valid command.
        let mut tokens = words.split(|c: char| !c.is_alphanumeric());
        if tokens.clone().any(|w| w == "stop")
            || words.ends_with("end voice")
            || words.ends_with("deja de escuchar")
            || words == "para"
        {
            return Self::Stop;
        }
        if tokens.any(|w| {
            matches!(
                w,
                "cancel" | "nevermind" | "don" | "dont" | "not" | "cancela" | "espera" | "pausa"
            )
        }) || words.contains("never mind")
        {
            return Self::Cancel;
        }
        let spoken = normalized(&words.replace(',', " ")).replace(" and then ", " then ");
        let revised = spoken
            .rsplit_once(" actually ")
            .or_else(|| spoken.rsplit_once(". no "));
        let inline = revised.and_then(|(before, _)| {
            if before.contains(" then ") || before.contains(" and ") {
                return None;
            }
            category(&target(before)?)
        });
        let spoken = revised.map_or(spoken.as_str(), |(_, last)| last);
        let correction = spoken
            .strip_prefix("actually ")
            .or_else(|| spoken.strip_prefix("no "))
            .or_else(|| revised.map(|_| spoken))
            .or_else(|| spoken.strip_suffix(" instead"));
        if let Some(change) = correction
            && let Some(kind) = inline.or(previous)
            && let Some(name) = change.strip_suffix(" one")
        {
            let name = name.strip_prefix("the ").unwrap_or(name);
            if name.is_empty()
                || name.split_whitespace().count() > 3
                || name.split_whitespace().any(|w| {
                    matches!(
                        w,
                        "it" | "other"
                            | "this"
                            | "that"
                            | "and"
                            | "then"
                            | "wait"
                            | "pause"
                            | "click"
                            | "open"
                            | "press"
                    )
                })
                || input.trim_end().ends_with('?')
            {
                return Self::Clarify;
            }
            return Self::Press(Buttons(VecDeque::from([format!("{name} {kind}")])));
        }
        // A leading "Wait, click … instead" replaces the whole direction.
        // A pause inside a sequence never means "continue straight away".
        let spoken = match spoken.strip_prefix("wait ") {
            Some(change) if change.ends_with(" instead") => change,
            _ => spoken,
        };
        if spoken
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| matches!(w, "wait" | "pause"))
            || spoken.contains("hold on")
        {
            return Self::Cancel;
        }
        let parts = if spoken.contains(" then ") {
            spoken.split(" then ").collect::<Vec<_>>()
        } else {
            spoken.split(" and ").collect()
        };
        if parts.len() > 4 || input.chars().count() > 1024 {
            return Self::Clarify;
        }
        match parts
            .into_iter()
            .map(target)
            .collect::<Option<VecDeque<_>>>()
        {
            Some(labels) => Self::Press(Buttons(labels)),
            None => Self::Clarify,
        }
    }
}

impl Buttons {
    pub fn single_category(&self) -> Option<&'static str> {
        if self.0.len() != 1 {
            return None;
        }
        category(&without_fillers(self.0.front()?))
    }

    /// A duplicate name, even on a disabled control, is not a unique target.
    pub fn locate<'a>(&self, labels: impl Iterator<Item = (&'a str, bool)>) -> Match {
        let Some(wanted) = self.0.front() else {
            return Match::Waiting;
        };
        let short = without_fillers(wanted);
        let position = ordinal(&short);
        let mut members = Vec::new();
        let mut exact = None;
        let mut alternate = None;
        let mut ambiguous = false;
        for (index, (name, enabled)) in labels.enumerate() {
            let name = normalized(name);
            if let Some((_, noun)) = position
                && category(&name) == Some(noun)
            {
                members.push((index, enabled, name.clone()));
            }
            if name == *wanted {
                if exact.replace((index, enabled)).is_some() {
                    return Match::Ambiguous;
                }
            } else if !short.is_empty() && name == short {
                ambiguous |= alternate.replace((index, enabled)).is_some();
            }
        }
        if exact.is_none() && ambiguous {
            return Match::Ambiguous;
        }
        let (index, enabled, actual) = if let Some((index, enabled)) = exact.or(alternate) {
            (index, enabled, wanted.as_str())
        } else if let Some((n, _)) = position
            && let Some((index, enabled, label)) = members.get(n)
        {
            if members.iter().filter(|(_, _, name)| name == label).count() != 1 {
                return Match::Ambiguous;
            }
            (*index, *enabled, label.as_str())
        } else {
            return Match::Waiting;
        };
        if !enabled {
            return Match::Waiting;
        }
        // Keep consequential controls with the person at the keyboard.
        const MANUAL: &[&str] = &[
            "allow",
            "authorize",
            "approve",
            "confirm",
            "send",
            "submit",
            "publish",
            "post",
            "buy",
            "purchase",
            "order",
            "pay",
            "payment",
            "sign",
            "transfer",
            "withdraw",
            "deposit",
            "delete",
            "erase",
            "remove",
            "discard",
            "install",
            "unlock",
            "export",
            "password",
            "reveal",
            "grant",
            "accept",
            "merge",
            "deploy",
            "execute",
            "run",
            "share",
            "yes",
            "ok",
            "continue",
            "connect",
            "permit",
            "enable",
            "agree",
            "save",
            "overwrite",
            "reset",
            "revoke",
            "trash",
            "destroy",
            "checkout",
            "subscribe",
            "unsubscribe",
            "trade",
            "swap",
            "enviar",
            "comprar",
            "pagar",
            "transferir",
            "confirmar",
            "aprobar",
            "aceptar",
            "eliminar",
            "borrar",
            "autorizar",
            "conectar",
            "publicar",
            "firmar",
            "exportar",
            "permitir",
            "guardar",
        ];
        if actual
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| MANUAL.contains(&word))
        {
            return Match::Manual;
        }
        Match::Found(index)
    }

    /// Advance only after the chosen window accepted the press.
    pub fn advance(&mut self) -> bool {
        self.0.pop_front();
        !self.0.is_empty()
    }
}
