//! Tolerant Valve KeyValues tokenizer/parser (VMT, soundscapes, soundscripts, manifests, mount.cfg...).
//! Keys are lowercased, values keep their case. `[...]` conditionals and `//` comments are ignored.

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub key: String,
    pub value: String,
    /// `Some` for a block (`key { ... }`), `None` for a `key value` pair.
    pub children: Option<Vec<Node>>,
}

pub fn tokenize(text: &str) -> Vec<String> {
    let b = text.as_bytes();
    let n = b.len();
    let mut tokens = Vec::new();
    let mut i = if text.starts_with('\u{feff}') { 3 } else { 0 };
    while i < n {
        let c = b[i];
        if matches!(c, b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        } else if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < n && b[i] != b'\n' {
                i += 1;
            }
        } else if c == b'{' || c == b'}' {
            tokens.push((c as char).to_string());
            i += 1;
        } else if c == b'"' {
            let j = b[i + 1..].iter().position(|&x| x == b'"').map_or(n, |p| i + 1 + p);
            tokens.push(text[i + 1..j].to_string());
            i = j + 1;
        } else {
            let mut j = i;
            while j < n && !matches!(b[j], b' ' | b'\t' | b'\r' | b'\n' | b'{' | b'}' | b'"') {
                j += 1;
            }
            let word = &text[i..j];
            i = j;
            if word.starts_with('[') && word.ends_with(']') {
                continue; // conditional e.g. [$X360]
            }
            tokens.push(word.to_string());
        }
    }
    tokens
}

/// Parses KeyValues text into a tree. Errors on a hostile nesting depth (no stack overflow).
pub fn parse(text: &str) -> Result<Vec<Node>, String> {
    let tokens = tokenize(text);
    let mut pos = 0;
    block(&tokens, &mut pos, 0)
}

fn block(tokens: &[String], pos: &mut usize, depth: usize) -> Result<Vec<Node>, String> {
    if depth + 1 > 64 {
        return Err("KeyValues nested too deeply".into());
    }
    let mut out = Vec::new();
    while *pos < tokens.len() {
        let t = &tokens[*pos];
        *pos += 1;
        if t == "}" {
            return Ok(out);
        }
        if t == "{" {
            out.push(Node { key: String::new(), value: String::new(), children: Some(block(tokens, pos, depth + 1)?) });
            continue;
        }
        let key = t.to_lowercase();
        match tokens.get(*pos).map(String::as_str) {
            Some("{") => {
                *pos += 1;
                out.push(Node { key, value: String::new(), children: Some(block(tokens, pos, depth + 1)?) });
            }
            None | Some("}") => out.push(Node { key, value: String::new(), children: None }),
            Some(v) => {
                *pos += 1;
                out.push(Node { key, value: v.to_string(), children: None });
            }
        }
    }
    Ok(out)
}

/// Depth-first walk over every node.
pub fn walk<'a>(nodes: &'a [Node], f: &mut impl FnMut(&'a Node)) {
    for n in nodes {
        f(n);
        if let Some(c) = &n.children {
            walk(c, f);
        }
    }
}

/// Every leaf pair at any depth, grouped by key (keys in first-seen order).
pub fn flatten(nodes: &[Node]) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    walk(nodes, &mut |n| {
        if n.children.is_some() {
            return;
        }
        match out.iter_mut().find(|(k, _)| *k == n.key) {
            Some((_, v)) => v.push(n.value.clone()),
            None => out.push((n.key.clone(), vec![n.value.clone()])),
        }
    });
    out
}
