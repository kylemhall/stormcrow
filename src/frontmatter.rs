//! Splits and joins the YAML block at the top of a markdown file without
//! interpreting it.

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("front matter: opening '---' without a closing '---'")]
pub struct Unterminated;

const DELIM: &str = "---";

/// Separates a leading front matter block from the body. When the document
/// has no front matter, the block is None and the body is the whole input.
/// CRLF line endings are normalized to LF.
pub fn split(input: &str) -> Result<(Option<String>, String), Unterminated> {
    let normalized = input.replace("\r\n", "\n");
    let Some(rest) = normalized.strip_prefix(DELIM) else {
        return Ok((None, normalized));
    };
    // The opening delimiter has to be a line of its own; a bare "---" with
    // nothing after it is just a horizontal rule.
    let Some(rest) = rest.strip_prefix('\n') else {
        return Ok((None, normalized));
    };
    let mut offset = 0;
    loop {
        let end = rest[offset..].find('\n');
        let line = match end {
            Some(end) => &rest[offset..offset + end],
            None => &rest[offset..],
        };
        if line == DELIM {
            let front_matter = rest[..offset].to_string();
            let body = match end {
                Some(end) => rest[offset + end + 1..].to_string(),
                None => String::new(),
            };
            return Ok((Some(front_matter), body));
        }
        match end {
            Some(end) => offset += end + 1,
            None => return Err(Unterminated),
        }
    }
}

/// The inverse of split. The front matter is written verbatim between the
/// delimiters, with a newline appended if it lacks one.
pub fn join(front_matter: &str, body: &str) -> String {
    let mut out = String::with_capacity(front_matter.len() + body.len() + 10);
    out.push_str(DELIM);
    out.push('\n');
    out.push_str(front_matter);
    if !front_matter.is_empty() && !front_matter.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(DELIM);
    out.push('\n');
    out.push_str(body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_cases() {
        struct Case {
            name: &'static str,
            input: &'static str,
            front_matter: Option<&'static str>,
            body: &'static str,
        }
        let cases = [
            Case { name: "no front matter", input: "just a body\n", front_matter: None, body: "just a body\n" },
            Case { name: "empty input", input: "", front_matter: None, body: "" },
            Case { name: "bare rule", input: "---", front_matter: None, body: "---" },
            Case {
                name: "rule with text",
                input: "--- not a delimiter\nbody",
                front_matter: None,
                body: "--- not a delimiter\nbody",
            },
            Case {
                name: "simple",
                input: "---\ntitle: x\n---\nbody\n",
                front_matter: Some("title: x\n"),
                body: "body\n",
            },
            Case {
                name: "crlf",
                input: "---\r\ntitle: x\r\n---\r\nbody\r\n",
                front_matter: Some("title: x\n"),
                body: "body\n",
            },
            Case { name: "empty front matter", input: "---\n---\nbody", front_matter: Some(""), body: "body" },
            Case { name: "no body", input: "---\ntitle: x\n---", front_matter: Some("title: x\n"), body: "" },
            Case {
                name: "rule inside body",
                input: "---\ntitle: x\n---\nabove\n---\nbelow\n",
                front_matter: Some("title: x\n"),
                body: "above\n---\nbelow\n",
            },
        ];
        for case in cases {
            let (front_matter, body) = split(case.input).unwrap_or_else(|e| panic!("{}: {e}", case.name));
            assert_eq!(front_matter.as_deref(), case.front_matter, "{}: front matter", case.name);
            assert_eq!(body, case.body, "{}: body", case.name);
        }
        assert_eq!(split("---\ntitle: x\nbody\n"), Err(Unterminated));
    }

    #[test]
    fn join_round_trip() {
        for front_matter in ["", "title: x\n", "title: x"] {
            for body in ["", "body\n", "\nleading blank\n---\nrule\n"] {
                let joined = join(front_matter, body);
                let (got_front_matter, got_body) = split(&joined).unwrap();
                let mut want = front_matter.to_string();
                if !want.is_empty() && !want.ends_with('\n') {
                    want.push('\n');
                }
                assert_eq!(got_front_matter.as_deref(), Some(want.as_str()), "{front_matter:?}/{body:?}");
                assert_eq!(got_body, body, "{front_matter:?}/{body:?}");
            }
        }
    }
}
