use crate::lines::{element_id, int, tokens, unquote};

#[derive(Debug, Clone, PartialEq)]
pub enum At {
    Anywhere,
    Element(u32),
    Points(Vec<[i64; 2]>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Drawing {
    pub op: String,
    pub at: At,
    pub text: Option<String>,
    pub id: Option<String>,
    pub color: Option<String>,
    pub width: Option<u32>,
    pub step: Option<u32>,
    pub keep: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DrawLine {
    Put(Drawing),
    Clear,
    Erase(String),
    EraseArea([i64; 4]),
}

const MAX_POINTS: usize = 65;

pub fn parse(line: &str) -> Option<Result<DrawLine, String>> {
    let (verb, rest) = line.trim().split_once(char::is_whitespace).unwrap_or((line.trim(), ""));
    let verb = verb.to_ascii_lowercase();
    let rest = rest.trim();
    let places = match verb.as_str() {
        "clear" => return Some(Ok(DrawLine::Clear)),
        "box" | "highlight" | "ellipse" | "erase" => 4..=4,
        "circle" => 3..=3,
        "line" | "arrow" => 4..=4,
        "stroke" | "pen" | "marker" => 4..=MAX_POINTS * 2,
        "label" | "card" | "text" | "step" => 2..=2,
        "answer" => 0..=2,
        "point" if rest.starts_with(|c: char| c == '#' || c.is_ascii_digit()) => 2..=2,
        _ => return None,
    };
    Some(read(&verb, rest, places))
}

fn quoted_end(s: &str) -> Option<usize> {
    let quote = s.chars().next()?;
    let mut escaped = false;
    for (i, c) in s.char_indices().skip(1) {
        if !escaped && c == quote {
            return Some(i + 1);
        }
        escaped = !escaped && c == '\\';
    }
    None
}

fn read(verb: &str, rest: &str, places: std::ops::RangeInclusive<usize>) -> Result<DrawLine, String> {
    let (head, text, tail) = match rest.find(['"', '\'']) {
        Some(at) => {
            let end = at + quoted_end(&rest[at..]).ok_or("unterminated string")?;
            (&rest[..at], Some(unquote(&rest[at..end])?), &rest[end..])
        }
        None => (rest, None, ""),
    };
    let mut d = Drawing {
        op: verb.into(),
        at: At::Anywhere,
        text: text.filter(|t| !t.trim().is_empty()),
        id: None,
        color: None,
        width: None,
        step: None,
        keep: false,
    };
    let mut numbers = Vec::new();
    let mut element = None;
    for word in tokens(head).chain(tokens(tail)) {
        if word.starts_with('#') {
            element = Some(element_id(word)?.0);
        } else if let Some(id) = word.strip_prefix('@') {
            d.id = Some(id.into());
        } else if let Some((key, value)) = word.split_once('=') {
            match key {
                "color" if value == "mint" => d.color = Some("mediumaquamarine".into()),
                "color" => d.color = Some(value.into()),
                "width" => d.width = Some(int(Some(value))?.clamp(1, 24) as u32),
                _ => {}
            }
        } else if word == "keep" {
            d.keep = true;
        } else if word != "straight" {
            numbers.push(int(Some(word))?);
        }
    }
    if verb == "step" {
        if numbers.is_empty() {
            return Err("step needs its number".into());
        }
        d.step = Some(numbers.remove(0).clamp(1, 99) as u32);
    }
    if verb == "erase"
        && let Some(id) = &d.id
    {
        return Ok(DrawLine::Erase(id.clone()));
    }
    if let Some(n) = element {
        d.at = At::Element(n);
        return Ok(DrawLine::Put(d));
    }
    if !places.contains(&numbers.len()) || (numbers.len() % 2 == 1 && verb != "circle") {
        return Err(format!("{verb} has the wrong number of coordinates"));
    }
    let n = &numbers;
    let points = match verb {
        "erase" => return Ok(DrawLine::EraseArea([n[0], n[1], n[2], n[3]])),
        "box" | "highlight" | "ellipse" => vec![[n[0], n[1]], [n[0] + n[2], n[1] + n[3]]],
        "circle" => vec![[n[0] - n[2], n[1] - n[2]], [n[0] + n[2], n[1] + n[2]]],
        "pen" | "marker" => {
            let mut at = [0, 0];
            n.chunks(2)
                .map(|d| {
                    at = [at[0] + d[0], at[1] + d[1]];
                    at
                })
                .collect()
        }
        _ => n.chunks(2).map(|p| [p[0], p[1]]).collect(),
    };
    if !points.is_empty() {
        d.at = At::Points(points);
    }
    Ok(DrawLine::Put(d))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(line: &str) -> Drawing {
        match parse(line) {
            Some(Ok(DrawLine::Put(d))) => d,
            other => panic!("{line}: {other:?}"),
        }
    }

    #[test]
    fn reads_every_shape() {
        let points = |line: &str, want: &[[i64; 2]]| assert_eq!(put(line).at, At::Points(want.to_vec()), "{line}");
        points("box 10 20 30 40", &[[10, 20], [40, 60]]);
        points("circle 50 50 10", &[[40, 40], [60, 60]]);
        points("pen 5 5 1 2 -3 4", &[[5, 5], [6, 7], [3, 11]]);
        points("stroke 1 2 3 4 5 6", &[[1, 2], [3, 4], [5, 6]]);
        points("point 100, 200 'Here'", &[[100, 200]]);
        assert_eq!(put("answer \"Hi\"").at, At::Anywhere);
        assert_eq!(put("point #4 \"Save\"").at, At::Element(4));

        let step = put(r##"step 2 #7 "Say \"hi\" @you keep" @go color=#ff0000 width=90 keep"##);
        assert_eq!((step.step, step.at), (Some(2), At::Element(7)));
        assert_eq!(step.text.as_deref(), Some("Say \"hi\" @you keep"));
        assert_eq!(
            (step.id.as_deref(), step.color.as_deref()),
            (Some("go"), Some("#ff0000"))
        );
        assert_eq!((step.width, step.keep), (Some(24), true));
    }

    #[test]
    fn erases_and_refuses() {
        assert_eq!(parse("clear"), Some(Ok(DrawLine::Clear)));
        assert_eq!(parse("erase @go"), Some(Ok(DrawLine::Erase("go".into()))));
        assert_eq!(parse("erase 1 2 3 4"), Some(Ok(DrawLine::EraseArea([1, 2, 3, 4]))));
        for bad in [
            "box 1 2 3",
            "circle 1 2",
            "line 1 2 3 4 5 6",
            "label 1 2 \"x",
            "step \"x\"",
            "pen 1 2 3",
        ] {
            assert!(parse(bad).unwrap().is_err(), "{bad}");
        }
        for other in ["click 1 2", "point \"Open the menu\"", "say \"box 1 2 3 4\"", "textual"] {
            assert_eq!(parse(other), None, "{other}");
        }
    }
}
