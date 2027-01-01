//! Local voice guidance. A choice describes a visible target, never an executable action.
use super::speech_words;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Control {
    pub id: String,
    pub label: String,
    pub group: &'static str,
    pub enabled: bool,
    pub current: bool,
}

impl Control {
    // A short label can lose its meaning outside the form. Describe its
    // purpose to the model without sending the user's actual field value.
    fn prompt_label(&self) -> &str {
        match (self.group, self.label.as_str()) {
            ("language", "From") => "From (source language of the original text)",
            ("language", "To") => "To (target language of the translation)",
            (_, label) => label,
        }
    }

    fn role(&self) -> &str {
        match self.group {
            "language" => "field",
            "sidebar" => "button",
            other => other.trim_end_matches('s'),
        }
    }
}

fn label_words(text: &str) -> String {
    speech_words(text, false)
        .replace('\'', "")
        .replace(" and ", " ")
}

// Exact label wins over a shared word (e.g. "model" in two titles).
fn named(controls: &[Control], query: &str) -> Vec<Control> {
    let query = label_words(query);
    if query.is_empty() {
        return Vec::new();
    }
    let needle = format!(" {query} ");
    let (mut exact, mut partial) = (Vec::new(), Vec::new());
    for c in controls {
        let label = label_words(&c.label);
        if label == query {
            exact.push(c.clone());
        } else if format!(" {label} ").contains(&needle) {
            partial.push(c.clone());
        }
    }
    if exact.is_empty() { partial } else { exact }
}

fn group_label(es: bool, group: &str) -> &str {
    if !es {
        return group;
    }
    match group {
        "sidebar" => "barra lateral",
        "tabs" => "pestañas",
        "pages" => "páginas",
        "voice controls" => "controles de voz",
        "language" => "idioma",
        "translation" => "traducción",
        "notes" => "notas",
        other => other,
    }
}

fn groups(controls: &[Control]) -> Vec<&'static str> {
    let mut names = Vec::new();
    for c in controls.iter().filter(|c| c.enabled) {
        if !names.contains(&c.group) {
            names.push(c.group);
        }
    }
    names
}

// Synonyms refer to labels. They neither create a target nor select a destination.
fn synonym(name: &str) -> &str {
    match name {
        "mic" | "micrófono" | "microfono" | "crown" => "microphone",
        "input" | "text box" | "message box" | "transcripción" | "transcripcion" => "transcript",
        "close"
        | "stop"
        | "cerrar"
        | "detener"
        | "detener voz"
        | "how to stop voice"
        | "how to stop listening" => "stop voice",
        "local ai" => "local",
        "nube" => "cloud",
        "connected apps" | "aplicaciones" => "apps",
        "dinero" => "money",
        "trabajo" => "work",
        "ajustes" | "configuración" | "configuracion" => "settings",
        "ayuda" => "help",
        "traducción" | "traduccion" => "translation",
        "traducir" => "translate",
        "idioma" | "idiomas" | "languages" => "language",
        "source" | "source language" | "input language" | "idioma de origen" | "origen" => "from",
        "target" | "target language" | "output language" | "idioma de destino" | "destino" => "to",
        "notas de voz" => "voice notes",
        "note" | "nota" | "notas" => "notes",
        "side bar" | "barra lateral" => "sidebar",
        "tab" | "pestaña" | "pestana" | "pestañas" | "pestanas" => "tabs",
        "page" | "página" | "pagina" | "páginas" | "paginas" => "pages",
        "voice control" | "controls" | "controles" | "control de voz" | "controles de voz" => {
            "voice controls"
        }
        other => other,
    }
}

fn name(words: &str) -> &str {
    let bare = strip(words, &["the ", "el ", "la ", "los ", "las "]).unwrap_or(words);
    synonym(
        bare.trim_end_matches(" button")
            .trim_start_matches("botón de ")
            .trim_start_matches("boton de "),
    )
}

fn strip<'a>(words: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    prefixes
        .iter()
        .find_map(|prefix| words.strip_prefix(prefix))
}

// Normalization is only for finding a label. The original transcript goes to the model unchanged.
fn position(words: &str) -> Option<usize> {
    let words = strip(
        words,
        &[
            "number ", "número ", "numero ", "option ", "choice ", "opción ", "opcion ",
        ],
    )
    .unwrap_or(words);
    let negative = strip(words, &["minus ", "negative ", "menos "]);
    let n = match negative.unwrap_or(words) {
        "one" | "first" | "uno" | "primero" | "primera" => 1,
        "two" | "too" | "second" | "dos" | "segundo" | "segunda" => 2,
        "three" | "third" | "tres" | "tercero" | "tercera" => 3,
        "four" | "fourth" | "cuatro" | "cuarto" | "cuarta" => 4,
        "five" | "fifth" | "cinco" => 5,
        "six" | "sixth" | "seis" => 6,
        "seven" | "seventh" | "siete" => 7,
        "eight" | "eighth" | "ocho" => 8,
        "nine" | "ninth" | "nueve" => 9,
        number => ["st", "nd", "rd", "th"]
            .into_iter()
            .find_map(|suffix| number.strip_suffix(suffix))
            .unwrap_or(number)
            .parse()
            .ok()?,
    };
    Some(if negative.is_some() { 0 } else { n })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Groups,
    Overview,
    Choices,
    Target(usize),
}

/// The order given to the user is the order used for a follow-up.
#[derive(Clone)]
pub struct Choice {
    options: Vec<Control>,
    focus: Focus,
}

impl Choice {
    pub fn overview_only(&self) -> bool {
        self.focus == Focus::Overview && self.options.is_empty()
    }

    pub fn target(&self) -> Option<&Control> {
        match self.focus {
            Focus::Target(i) => self.options.get(i),
            _ => None,
        }
    }

    pub fn asking(&self) -> bool {
        self.target().is_none()
    }

    pub fn choosing_control(&self) -> bool {
        self.focus == Focus::Choices
    }

    pub fn still_visible(&self, screen: &[Control]) -> bool {
        // Speech can list choices in a different order from their on-screen positions.
        !self.options.is_empty()
            && self
                .options
                .iter()
                .all(|option| option.enabled && screen.contains(option))
    }

    fn point(&self, index: Option<usize>) -> Guide {
        let Some(i) = index.filter(|&i| i < self.options.len()) else {
            return Guide::Unavailable;
        };
        Guide::Choose(Self {
            focus: Focus::Target(i),
            ..self.clone()
        })
    }

    // Resolve positions on the offered list before changing its order. The
    // same operation works for any group and for an already narrowed list.
    fn subset(input: &str, options: &[Control]) -> Option<Guide> {
        let request = strip(input, &["name ", "list "]).unwrap_or(input);
        let (edge, rest) = name(request).split_once(' ')?;
        if !matches!(edge, "first" | "last") {
            return None;
        }
        let (count, description) = rest.split_once(' ')?;
        let count = position(count)?;
        let (group, reverse) = match description.split_once(" in ") {
            Some((group, order)) if order.split_whitespace().next() == Some("reverse") => {
                (group, true)
            }
            _ => (description, false),
        };
        let mut items: Vec<_> = options
            .iter()
            .filter(|c| c.enabled && c.group == group)
            .cloned()
            .collect();
        if items.is_empty() {
            return None;
        }
        if count == 0 || count > items.len() {
            return Some(Guide::Unavailable);
        }
        if edge == "first" {
            items.truncate(count);
        } else {
            items.drain(..items.len() - count);
        }
        if reverse {
            items.reverse();
        }
        Some(Guide::present(items))
    }

    fn resolve(&self, input: &str) -> Option<Guide> {
        let phrase = name(input);
        if let Some(list) = Self::subset(phrase, &self.options) {
            return Some(list);
        }
        let words = [
            " one", " option", " tab", " field", " page", " control", " choice",
        ]
        .into_iter()
        .find_map(|suffix| phrase.strip_suffix(suffix))
        .unwrap_or(phrase);
        let index = position(phrase).or_else(|| position(words));
        let last = matches!(words, "last" | "última" | "último");
        if self.focus == Focus::Groups {
            let names = groups(&self.options);
            let group = if last {
                *names.last()?
            } else if let Some(n) = index {
                let Some(&group) = n.checked_sub(1).and_then(|i| names.get(i)) else {
                    return Some(Guide::Unavailable);
                };
                group
            } else {
                let Some(group) = names.into_iter().find(|&g| g == words) else {
                    let hits = named(&self.options, words);
                    return (!hits.is_empty()).then(|| Guide::present(hits));
                };
                group
            };
            return Some(Guide::present(
                self.options
                    .iter()
                    .filter(|c| c.group == group)
                    .cloned()
                    .collect(),
            ));
        }
        if (words.contains(" or ") || words.contains(" o "))
            && let Some((_, list)) = self.alternatives(words)
        {
            return Some(list);
        }
        if last {
            return Some(self.point(self.options.len().checked_sub(1)));
        }
        if let Some(n) = index {
            return Some(self.point(n.checked_sub(1)));
        }
        let active = self.options.iter().position(|c| c.current);
        let reference = match self.focus {
            Focus::Target(i) => Some(i),
            _ => active,
        };
        let index = match words {
            "active" | "current" | "selected" | "actual" => active,
            "next" | "siguiente" => reference.map(|i| i + 1),
            "previous" | "anterior" => reference.and_then(|i| i.checked_sub(1)),
            _ => {
                let other = matches!(words, "other" | "another" | "otra" | "otro");
                let hits = if other {
                    self.options
                        .iter()
                        .enumerate()
                        .filter_map(|(i, c)| (Some(i) != reference).then_some(c))
                        .cloned()
                        .collect()
                } else {
                    named(&self.options, words)
                };
                match hits.as_slice() {
                    [] if !other => return None,
                    [only] => self.options.iter().position(|c| c == only),
                    _ => return Some(Guide::present(hits)),
                }
            }
        };
        Some(self.point(index))
    }

    // Read consecutive labels at the end of an utterance in spoken order. A
    // person can introduce a list. A model response has to match the entire list.
    fn alternatives<'a>(&self, words: &'a str) -> Option<(&'a str, Guide)> {
        let mut rest = words;
        let mut ordered = Vec::new();
        while !rest.is_empty() {
            let Some((head, next)) = self
                .options
                .iter()
                .filter_map(|c| {
                    let label = label_words(&c.label);
                    let head = rest.strip_suffix(&label)?;
                    (head.is_empty() || head.ends_with(' ')).then_some((head.trim_end(), c))
                })
                .min_by_key(|(head, _)| head.len())
            else {
                break;
            };
            if ordered.contains(next) {
                return None;
            }
            ordered.push(next.clone());
            rest = head
                .strip_suffix(" or")
                .or_else(|| head.strip_suffix(" o"))
                .unwrap_or(head);
        }
        if ordered.len() < 2 {
            return None;
        }
        ordered.reverse();
        Some((rest, Guide::present(ordered)))
    }

    // An indirect correction can reopen the same list after a highlight.
    // Keep its target for questions about the last highlight, but drop an
    // unanswered menu when the user changes subjects.
    pub fn prepare_reply(&mut self, input: &str) -> bool {
        if self.focus == Focus::Groups {
            return false;
        }
        let words = label_words(input);
        let asking = matches!(
            words.split_whitespace().next(),
            Some(
                "which"
                    | "what"
                    | "where"
                    | "name"
                    | "list"
                    | "show"
                    | "find"
                    | "cuál"
                    | "qué"
                    | "dónde"
            )
        );
        let mut previous = "";
        for word in words.split_whitespace() {
            let reference = matches!(
                (previous, word),
                ("which" | "the" | "this" | "that", "one" | "ones")
                    | ("of", "these" | "those" | "them")
                    | ("de", "estos" | "estas" | "ellos" | "ellas")
            );
            let role = matches!(
                word.trim_end_matches('s'),
                "option"
                    | "choice"
                    | "control"
                    | "button"
                    | "pestaña"
                    | "campo"
                    | "botón"
                    | "opción"
            ) || self
                .options
                .iter()
                .any(|c| word == c.group || word == c.role());
            if reference || self.asking() && asking && role {
                self.focus = Focus::Choices;
                return true;
            }
            previous = word;
        }
        self.target().is_some()
    }

    /// Resolve the entire selection in the order the speaker heard. A model
    /// can suggest indices or labels. It cannot supply instructions or actions.
    pub fn selection(&self, reply: &str) -> String {
        let numbered = || {
            let answer = reply.trim().trim_end_matches('.').trim_matches(['[', ']']);
            let mut selected = Vec::new();
            for part in answer.split(',') {
                let index = part.trim().parse::<usize>().ok()?.checked_sub(1)?;
                let item = self.options.get(index)?;
                if !selected.contains(item) {
                    selected.push(item.clone());
                }
            }
            Some(Guide::present(selected))
        };
        numbered()
            .or_else(|| self.suggestion(reply))
            .and_then(|g| g.choice().map(|c| c.feedback(false)))
            .unwrap_or_else(|| "I can’t match that to these choices.".into())
    }

    /// Only complete titles from the same list can move the highlight.
    pub fn suggestion(&self, reply: &str) -> Option<Guide> {
        if !self.choosing_control() {
            return None;
        }
        let words = label_words(reply);
        if let Some(("", list)) = self.alternatives(&words) {
            return Some(list);
        }
        let index = self
            .options
            .iter()
            .position(|item| label_words(&item.label) == words)?;
        Some(self.point(Some(index)))
    }

    pub fn accepts_answer(&self, input: &str) -> bool {
        // A speaker can echo the whole question. Only a single selection can interrupt it.
        self.asking()
            && matches!(
                self.resolve(input),
                Some(Guide::Choose(choice)) if self.focus == Focus::Groups || choice.target().is_some()
            )
    }

    fn names(&self) -> Vec<&str> {
        if self.focus == Focus::Groups {
            groups(&self.options)
        } else {
            self.options.iter().map(|c| c.label.as_str()).collect()
        }
    }

    pub fn feedback(&self, es: bool) -> String {
        let label = |name: &str| match (es, name) {
            (true, "From") => "Origen".to_owned(),
            (true, "To") => "Destino".to_owned(),
            _ => group_label(es, name).to_owned(),
        };
        if let Some(target) = self.target() {
            return format!("{}.", label(&target.label));
        }
        let mut names: Vec<_> = self.names().into_iter().map(label).collect();
        let last = names.pop().unwrap_or_default();
        let question = match (es, names.is_empty()) {
            (_, true) => format!("{last}?"),
            (true, false) => format!("¿{} o {last}?", names.join(", ")),
            (false, false) => format!("{} or {last}?", names.join(", ")),
        };
        match (self.focus, es) {
            (Focus::Groups | Focus::Overview, true) => {
                format!("Puedo responder y señalar. Tú decides dónde hacer clic. {question}")
            }
            (Focus::Groups | Focus::Overview, false) => {
                format!(
                    "I can answer questions. You decide what to click. Should I point to {question}"
                )
            }
            _ => question,
        }
    }
}

pub enum Guide {
    Choose(Choice),
    Unavailable,
}

impl Guide {
    pub fn choice(&self) -> Option<&Choice> {
        match self {
            Self::Choose(choice) => Some(choice),
            Self::Unavailable => None,
        }
    }

    fn present(options: Vec<Control>) -> Self {
        let focus = match options.len() {
            0 => return Self::Unavailable,
            1 => Focus::Target(0),
            _ => Focus::Choices,
        };
        Self::Choose(Choice { options, focus })
    }

    pub fn request(input: &str, screen: &[Control], prior: Option<&Choice>) -> Option<Self> {
        // Recognition sometimes combines several short answers. Apply them in order
        // only if each is guidance. Keep an ordinary mixed question intact for the model.
        let ends = ['.', '?', '!', '…', ';', '\n'];
        let text = input.trim().trim_end_matches(ends);
        if text.contains(ends) {
            let mut result = None;
            for clause in text.split(ends).map(str::trim).filter(|s| !s.is_empty()) {
                let previous = result.as_ref().map_or(prior, Self::choice);
                let Some(next) = Self::single(clause, screen, previous) else {
                    return Self::single(input, screen, prior);
                };
                result = Some(next);
            }
            return result;
        }
        Self::single(input, screen, prior)
    }

    fn single(input: &str, screen: &[Control], prior: Option<&Choice>) -> Option<Self> {
        // Preserve negative positions, which ordinary speech punctuation stripping would erase.
        let signed = format!(" {input}")
            .replace(" -", " minus ")
            .replace('−', " minus ");
        let words = label_words(&signed);
        let words = words
            .trim_start_matches("please ")
            .trim_end_matches(" please");
        let words = strip(words, &["can you ", "could you ", "would you "]).unwrap_or(words);
        let correction = strip(
            words,
            &["actually ", "mejor ", "no ", "i meant ", "i mean "],
        );
        let revised = correction.unwrap_or(words);
        let overview = strip(revised, &["what can you ", "what are you able to "])
            .and_then(|q| strip(q, &["do", "highlight", "show me", "point to"]))
            .is_some_and(|scope| {
                matches!(
                    scope,
                    "" | " here"
                        | " right now"
                        | " in this window"
                        | " on this screen"
                        | " in cloak"
                )
            });
        if overview
            || matches!(
                revised,
                "what can i do here"
                    | "what can you do on this page"
                    | "qué puedes hacer"
                    | "qué puedes hacer aquí"
                    | "que puedes hacer aqui"
                    | "what are my options"
            )
        {
            let options: Vec<_> = screen.iter().filter(|c| c.enabled).cloned().collect();
            let focus = if groups(&options).len() > 1 {
                Focus::Groups
            } else {
                Focus::Overview
            };
            return Some(Self::Choose(Choice { options, focus }));
        }
        // Read back the actual menu for capability questions, even with a very small model.
        let list = strip(revised, &["which ", "what "])
            .and_then(|question| {
                let (topic, verb) = question.split_once(" can you ")?;
                ["point to", "highlight", "show"]
                    .iter()
                    .any(|v| verb.starts_with(v))
                    .then_some(topic)
            })
            .or_else(|| revised.strip_prefix("list "))
            .filter(|topic| screen.iter().any(|c| c.group == name(topic)));
        let request = strip(
            revised,
            &[
                "show me ",
                "highlight ",
                "circle ",
                "point to ",
                "where is ",
                "where are ",
                "where do i change ",
                "where can i change ",
                "how do i change ",
                "where's ",
                "muéstrame ",
                "muestrame ",
                "dónde está ",
                "donde esta ",
                "señala ",
            ],
        )
        .or(list);
        let query = request.unwrap_or(revised);
        let query = [" actually ", " mejor ", " i meant ", " i mean "]
            .into_iter()
            .filter_map(|word| query.rsplit_once(word))
            .max_by_key(|(head, _)| head.len())
            .map_or(query, |(_, tail)| {
                strip(tail, &["show me ", "highlight ", "point to "]).unwrap_or(tail)
            });
        let query = name(query);
        if let Some(choice) = prior
            && let Some(resolved) = choice.resolve(query)
        {
            return Some(if choice.still_visible(screen) {
                resolved
            } else {
                Self::Unavailable
            });
        }
        if let Some(list) = Choice::subset(query, screen) {
            return Some(list);
        }
        let request = request.or(correction.filter(|_| prior.is_some()))?;
        let scoped = [
            (" tab", "tabs"),
            (" page", "pages"),
            (" control", "voice controls"),
        ]
        .into_iter()
        .find_map(|(suffix, group)| query.strip_suffix(suffix).map(|q| (q, group)));
        if let Some((q, group)) = scoped {
            let options = screen
                .iter()
                .filter(|c| c.enabled && c.group == group)
                .cloned()
                .collect();
            return Some(
                Choice {
                    options,
                    focus: Focus::Choices,
                }
                .resolve(q)
                .unwrap_or(Self::Unavailable),
            );
        }
        let mut hits: Vec<_> = screen
            .iter()
            .filter(|c| c.group == query)
            .cloned()
            .collect();
        if hits.is_empty() {
            hits = named(screen, query);
            if hits.is_empty() && query == "chat" {
                hits = named(screen, "quill");
            }
        }
        if hits.is_empty() {
            // Leave unrelated questions ("show me a recipe") for the local model.
            return (request.ends_with(" button")
                || request.starts_with("botón ")
                || revised.starts_with("highlight ")
                || revised.starts_with("point to ")
                || matches!(
                    query,
                    "tabs"
                        | "pages"
                        | "sidebar"
                        | "voice controls"
                        | "language"
                        | "from"
                        | "to"
                        | "translate"
                        | "voice notes"
                        | "send"
                        | "copy"
                        | "example"
                        | "font"
                        | "line spacing"
                ))
            .then_some(Self::Unavailable);
        }
        hits.retain(|c| c.enabled);
        if let [only] = hits.as_slice() {
            let options: Vec<_> = screen
                .iter()
                .filter(|c| c.enabled && c.group == only.group)
                .cloned()
                .collect();
            let index = options.iter().position(|c| c == only)?;
            return Some(Self::Choose(Choice {
                options,
                focus: Focus::Target(index),
            }));
        }
        Some(Self::present(hits))
    }
}

/// Per-turn local model context. Only fixed UI labels are included, never field values or raw ids.
pub struct VoicePrompt {
    pub instructions: String,
    pub menu: Option<Choice>,
}

impl VoicePrompt {
    pub fn new(screen: &[Control], prior: Option<&Choice>) -> Self {
        let prior = prior.filter(|c| c.still_visible(screen));
        let menu = prior.filter(|c| c.choosing_control()).cloned();
        if let Some(choice) = &menu {
            let mut instructions = String::from(
                "You match the spoken request to the numbered controls below. Use the meanings of \
                 the labels, including abbreviations. Choose only from this list. Respond with the \
                 matching number, or comma-separated numbers in the requested order. If none fit, \
                 respond with 0. Give numbers only. You cannot click or take actions.",
            );
            for (i, item) in choice.options.iter().enumerate() {
                let active = if item.current { " (active)" } else { "" };
                instructions.push_str(&format!(
                    "\n{}. {} {}{active}",
                    i + 1,
                    item.prompt_label(),
                    item.role()
                ));
            }
            return Self { instructions, menu };
        }
        let mut instructions = String::from(
            "You are Quill, a conversational assistant in Cloak Voice. You can answer questions, write, \
             translate and calculate. Answer in the speaker’s language. If they correct themselves, \
             answer only the corrected request. Use plain spoken text, usually one or two short sentences. \
             Use the previous answer for follow-ups. For calculations, give one equation, \
             starting with the known quantities and ending with the result and units. \
             Use only tools provided on this turn. \
             The user can say “Stop listening” to end the call. You cannot click or approve actions by voice.",
        );
        let names = groups(screen);
        if names.is_empty() {
            instructions.push_str(" No controls are available for pointing on this turn.");
            return Self { instructions, menu };
        }
        instructions.push_str(
            " These are the controls you can point to in this window. Only the user can click them. \
             You know their names and which are active. You cannot see inside a tab or infer its features. \
             The user can say “Show me” with a group or name, then clarify by name, position, next or previous.",
        );
        for group in names {
            instructions.push_str(&format!("\n{group} in screen order:"));
            for item in screen.iter().filter(|c| c.enabled && c.group == group) {
                let active = if item.current { " (active)" } else { "" };
                instructions.push_str(&format!(" [{}{active}]", item.prompt_label()));
            }
        }
        if let Some(choice) = prior {
            instructions.push_str("\nUse this spoken order for follow-ups:");
            for (i, label) in choice.names().iter().enumerate() {
                instructions.push_str(&format!("\n{}. [{label}]", i + 1));
            }
            if let Some(target) = choice.target() {
                instructions.push_str(&format!(
                    "\nYour most recent action was pointing to \"{}\". You highlighted it without clicking. \
                     This happened before the current question, even if it is absent from the chat history.",
                    target.label
                ));
            }
        } else {
            instructions.push_str(
                "\nNo control list is pending. If the speaker refers to a position without \
                 saying which list, ask which list they mean. Do not pick one yourself.",
            );
        }
        Self { instructions, menu }
    }
}
