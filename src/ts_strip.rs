use crate::db::SourceFile;
use std::collections::{HashMap, HashSet};

/// Bundle and transpile a multi-file TypeScript/JavaScript app into a single CommonJS/IIFE-style
/// JavaScript module that QuickJS evaluates with `__apps_sdk` bound as the `"apps"` / `"link"` module.
///
/// The resulting JS script returns the default export of `index.ts` (or `index.js`).
pub fn bundle_app_source(files: &[SourceFile]) -> Result<String, String> {
    let mut map: HashMap<String, String> = HashMap::new();
    for f in files {
        let norm = normalize_path(&f.path);
        map.insert(norm, f.content.clone());
    }

    let entry = if map.contains_key("index.ts") {
        "index.ts"
    } else if map.contains_key("index.js") {
        "index.js"
    } else if map.contains_key("src/index.ts") {
        "src/index.ts"
    } else if map.contains_key("src/index.js") {
        "src/index.js"
    } else {
        return Err("App source must include a root index.ts or index.js".to_string());
    };

    let mut visited = HashSet::new();
    let mut order = Vec::new();
    collect_deps(entry, &map, &mut visited, &mut order)?;

    let mut out = String::with_capacity(4096);
    out.push_str("(function(__apps_sdk) {\n");
    out.push_str("  const __modules = Object.create(null);\n");
    out.push_str("  const __cache = Object.create(null);\n");
    out.push_str("  function __require(id) {\n");
    out.push_str("    if (id === 'apps' || id === 'link' || id === '@executor-js/apps') return __apps_sdk;\n");
    out.push_str("    if (__cache[id]) return __cache[id].exports;\n");
    out.push_str("    if (!__modules[id]) throw new Error('Cannot find module: ' + id);\n");
    out.push_str("    const mod = { exports: {} };\n");
    out.push_str("    __cache[id] = mod;\n");
    out.push_str("    __modules[id](mod, mod.exports, __require);\n");
    out.push_str("    return mod.exports;\n");
    out.push_str("  }\n");

    for mod_path in &order {
        let src = map
            .get(mod_path)
            .ok_or_else(|| format!("Missing source file: {mod_path}"))?;
        let js = transform_esm_to_cjs(&strip_typescript(src), mod_path, &map);
        out.push_str(&format!(
            "  __modules[{}] = new Function('module', 'exports', 'require', {});\n",
            serde_json::to_string(mod_path).unwrap(),
            serde_json::to_string(&js).unwrap()
        ));
    }

    out.push_str(&format!(
        "  const __entry = __require({});\n  return __entry && __entry.__esModule ? __entry.default : (__entry.default ?? __entry);\n",
        serde_json::to_string(entry).unwrap()
    ));
    out.push_str("})(__apps_sdk)\n");
    Ok(out)
}

fn normalize_path(p: &str) -> String {
    let trimmed = p.trim().trim_start_matches("./").trim_start_matches('/');
    trimmed.replace('\\', "/")
}

fn resolve_relative(
    from_file: &str,
    spec: &str,
    files: &HashMap<String, String>,
) -> Option<String> {
    if !spec.starts_with('.') {
        return None;
    }
    let dir = match from_file.rfind('/') {
        Some(idx) => &from_file[..idx],
        None => "",
    };
    let mut parts: Vec<&str> = if dir.is_empty() {
        Vec::new()
    } else {
        dir.split('/').collect()
    };
    for seg in spec.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    let base = parts.join("/");
    let candidates = [
        base.clone(),
        format!("{base}.ts"),
        format!("{base}.js"),
        format!("{base}/index.ts"),
        format!("{base}/index.js"),
    ];
    candidates.into_iter().find(|c| files.contains_key(c))
}

fn collect_deps(
    file: &str,
    map: &HashMap<String, String>,
    visited: &mut HashSet<String>,
    order: &mut Vec<String>,
) -> Result<(), String> {
    if visited.contains(file) {
        return Ok(());
    }
    visited.insert(file.to_string());
    if let Some(src) = map.get(file) {
        for spec in extract_import_specifiers(src) {
            if let Some(resolved) = resolve_relative(file, &spec, map) {
                collect_deps(&resolved, map, visited, order)?;
            }
        }
    }
    order.push(file.to_string());
    Ok(())
}

fn module_source(tokens: &[Token], i: usize) -> Option<usize> {
    let j = next_sig(tokens, i + 1)?;
    if tokens[i].text == "import" && tokens[j].kind == TokKind::String {
        return Some(j);
    }
    if tokens[i].text == "export" && !matches!(tokens[j].text.as_str(), "{" | "*") {
        return None;
    }
    for k in j..tokens.len() {
        match tokens[k].text.as_str() {
            ";" | "(" => return None,
            "from" => {
                let n = next_sig(tokens, k + 1)?;
                if tokens[n].kind == TokKind::String {
                    return Some(n);
                }
            }
            _ => {}
        }
    }
    None
}
fn extract_import_specifiers(src: &str) -> Vec<String> {
    let tokens = tokenize(src);
    tokens
        .iter()
        .enumerate()
        .filter(|(i, t)| {
            matches!(t.text.as_str(), "import" | "export") && is_stmt_start(&tokens, *i)
        })
        .filter_map(|(i, _)| module_source(&tokens, i))
        .filter_map(|i| extract_quoted(&tokens[i].text))
        .collect()
}

fn extract_quoted(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let quote = bytes[0];
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let rest = &s[1..];
    let end = rest.find(quote as char)?;
    Some(rest[..end].to_string())
}

/// Transpile a TypeScript/ESM module into plain CommonJS JS runnable in QuickJS.
pub fn transpile_ts_module(src: &str, current_file: &str) -> Result<String, String> {
    let stripped = strip_typescript(src);
    let cjs = transform_esm_to_cjs(&stripped, current_file, &HashMap::new());
    Ok(cjs)
}

/// Strip TypeScript syntax (types, interfaces, type aliases, `import type`, `as T`, `satisfies T`,
/// parameter & variable type annotations, return types, generic calls/functions) while preserving
/// string literals, template literals, regexes, and comments cleanly.
pub fn strip_typescript(src: &str) -> String {
    let tokens = tokenize(src);
    let mut out = String::with_capacity(src.len());
    let n = tokens.len();
    let mut i = 0;

    // Track brace/paren depth and whether we're inside an object literal vs parameter list
    let mut ternary_depth: usize = 0;

    while i < n {
        let tok = &tokens[i];

        if tok.text == "!"
            && prev_sig(&tokens, i).is_some_and(|p| {
                !tokens[p + 1..i]
                    .iter()
                    .any(|t| t.text.contains(['\n', '\r', '\u{2028}', '\u{2029}']))
                    && ((tokens[p].kind == TokKind::Ident
                        && !matches!(
                            tokens[p].text.as_str(),
                            "return"
                                | "await"
                                | "yield"
                                | "throw"
                                | "typeof"
                                | "void"
                                | "delete"
                                | "new"
                                | "case"
                                | "in"
                                | "of"
                                | "else"
                                | "do"
                                | "instanceof"
                                | "default"
                        ))
                        || matches!(tokens[p].text.as_str(), "]" | ")"))
            })
            && next_sig(&tokens, i + 1).is_none_or(|n| {
                matches!(
                    tokens[n].text.as_str(),
                    "." | ";" | "," | ")" | "]" | "}" | "[" | "("
                )
            })
        {
            i += 1;
            continue;
        }
        // 1. Skip `import type ...;`
        if tok.kind == TokKind::Ident
            && tok.text == "import"
            && let Some(next_i) = next_sig(&tokens, i + 1)
            && tokens[next_i].kind == TokKind::Ident
            && tokens[next_i].text == "type"
        {
            // Check if it's `import type { ... } from ...;` or `import type Foo from ...;`
            if let Some(after) = next_sig(&tokens, next_i + 1)
                && tokens[after].text != "from"
                && tokens[after].text != ","
            {
                i = skip_statement(&tokens, i);
                continue;
            }
        }

        // 2. Skip `export type ...;` or `export interface ... { ... }`
        if tok.kind == TokKind::Ident
            && tok.text == "export"
            && let Some(next_i) = next_sig(&tokens, i + 1)
            && tokens[next_i].kind == TokKind::Ident
            && (tokens[next_i].text == "type" || tokens[next_i].text == "interface")
            && let Some(after) = next_sig(&tokens, next_i + 1)
            && (tokens[after].kind == TokKind::Ident || tokens[after].text == "{")
        {
            if tokens[next_i].text == "interface" {
                i = skip_interface(&tokens, next_i);
            } else {
                i = skip_type_alias(&tokens, next_i);
            }
            continue;
        }

        // 3. Skip top-level or statement `interface Foo ... { ... }`
        if tok.kind == TokKind::Ident
            && tok.text == "interface"
            && is_stmt_start(&tokens, i)
            && let Some(next_i) = next_sig(&tokens, i + 1)
            && tokens[next_i].kind == TokKind::Ident
        {
            i = skip_interface(&tokens, i);
            continue;
        }

        // 4. Skip `type Foo = ...;` or `type Foo<T> = ...;`
        if tok.kind == TokKind::Ident
            && tok.text == "type"
            && is_stmt_start(&tokens, i)
            && let Some(name_i) = next_sig(&tokens, i + 1)
            && tokens[name_i].kind == TokKind::Ident
            && let Some(eq_or_lt) = next_sig(&tokens, name_i + 1)
            && (tokens[eq_or_lt].text == "=" || tokens[eq_or_lt].text == "<")
        {
            i = skip_type_alias(&tokens, i);
            continue;
        }

        // 5. Strip `type` inside named import braces: `import { type QueryContext, query } from "apps"`
        if tok.kind == TokKind::Ident
            && tok.text == "type"
            && let Some(prev_i) = prev_sig(&tokens, i)
            && (tokens[prev_i].text == "{" || tokens[prev_i].text == ",")
            && let Some(next_i) = next_sig(&tokens, i + 1)
            && tokens[next_i].kind == TokKind::Ident
            && tokens[next_i].text != ":"
            && tokens[next_i].text != ","
            && tokens[next_i].text != "}"
        {
            // Check we are inside an import/export clause by looking backwards for `import` or `export`
            if is_inside_import_or_export_clause(&tokens, i) {
                // Skip `type Name` (and optional `as Alias`) plus trailing comma
                let mut j = next_i + 1;
                if let Some(as_i) = next_sig(&tokens, j)
                    && tokens[as_i].text == "as"
                    && let Some(alias_i) = next_sig(&tokens, as_i + 1)
                {
                    j = alias_i + 1;
                }
                if let Some(comma_i) = next_sig(&tokens, j)
                    && tokens[comma_i].text == ","
                {
                    j = comma_i + 1;
                }
                i = j;
                continue;
            }
        }

        // 6. Strip `as Type` / `as const` / `satisfies Type`
        if tok.kind == TokKind::Ident
            && (tok.text == "as" || tok.text == "satisfies")
            && !is_inside_import_or_export_clause(&tokens, i)
            && let Some(prev_i) = prev_sig(&tokens, i)
        {
            let p = &tokens[prev_i];
            if p.kind == TokKind::Ident
                || p.kind == TokKind::Number
                || p.kind == TokKind::String
                || p.text == ")"
                || p.text == "]"
                || p.text == "}"
            {
                i = skip_type_expr(&tokens, i + 1, false);
                continue;
            }
        }

        // 7. Strip `readonly` modifier in parameter / property contexts (not variable names)
        if tok.kind == TokKind::Ident
            && tok.text == "readonly"
            && let Some(next_i) = next_sig(&tokens, i + 1)
            && tokens[next_i].kind == TokKind::Ident
            && tokens[next_i].text != ":"
            && tokens[next_i].text != "="
            && tokens[next_i].text != ","
            && tokens[next_i].text != ")"
        {
            i += 1;
            continue;
        }

        // 8. Track ternary `?`
        if tok.text == "?" {
            // Check if it's an optional parameter `foo?: Type` inside parens
            if let Some(next_i) = next_sig(&tokens, i + 1)
                && tokens[next_i].text == ":"
                && let Some(prev_i) = prev_sig(&tokens, i)
                && tokens[prev_i].kind == TokKind::Ident
                && is_param_or_decl_colon(&tokens, next_i)
            {
                // Strip `?` and `: Type`
                i = skip_type_expr(&tokens, next_i + 1, true);
                continue;
            }
            // Otherwise it might be ternary
            if !matches!(
                next_sig(&tokens, i + 1).map(|j| tokens[j].text.as_str()),
                Some(".")
            ) {
                ternary_depth += 1;
            }
            out.push_str(&tok.text);
            i += 1;
            continue;
        }

        // 9. Strip `: Type` annotations in:
        //    - function/arrow parameters: `(ctx: Context, { name }: { name: string })`
        //    - return types: `): Promise<Foo> =>` or `): Foo {`
        //    - variable declarations: `const x: Foo = ...` / `let y: Bar;`
        if tok.text == ":" {
            if ternary_depth > 0 {
                ternary_depth -= 1;
                out.push(':');
                i += 1;
                continue;
            }
            if is_return_type_colon(&tokens, i) {
                i = skip_type_expr(&tokens, i + 1, false);
                continue;
            }
            if is_param_or_decl_colon(&tokens, i) {
                i = skip_type_expr(&tokens, i + 1, true);
                continue;
            }
        }

        // Type parameter declarations can contain defaults (`<T = string>`).
        // At call sites, `=` and binary operators still signal JS expressions.
        if tok.text == "<"
            && let Some(end) = match_generic_angle(&tokens, i)
            && let Some(paren) = next_sig(&tokens, end)
            && tokens[paren].text == "("
        {
            let types = &tokens[i + 1..end - 1];
            let declaration = starts_type_parameters(types) && is_paren_param_list(&tokens, paren);
            let call = prev_sig(&tokens, i).is_some_and(|prev| {
                tokens[prev].kind == TokKind::Ident
                    && !matches!(tokens[prev].text.as_str(), "return" | "if" | "while")
                    && looks_like_type_list(types, prev + 1 == i || end == paren)
            });
            if declaration || call {
                i = end;
                continue;
            }
        }

        out.push_str(&tok.text);
        i += 1;
    }

    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokKind {
    Ident,
    Number,
    String,
    Punct,
    Whitespace,
    Comment,
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokKind,
    text: String,
}

fn tokenize(src: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0;

    while i < n {
        let b = bytes[i];

        // Whitespace
        if b.is_ascii_whitespace() {
            let start = i;
            while i < n && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            tokens.push(Token {
                kind: TokKind::Whitespace,
                text: src[start..i].to_string(),
            });
            continue;
        }

        // Line comment
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
            let start = i;
            i += 2;
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            tokens.push(Token {
                kind: TokKind::Comment,
                text: src[start..i].to_string(),
            });
            continue;
        }

        // Block comment
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            while i + 1 < n && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = if i + 1 < n { i + 2 } else { n };
            tokens.push(Token {
                kind: TokKind::Comment,
                text: src[start..i].to_string(),
            });
            continue;
        }

        // A slash in expression position starts a regular expression.
        if b == b'/'
            && prev_sig(&tokens, tokens.len()).is_none_or(|p| {
                matches!(
                    tokens[p].text.as_str(),
                    "=" | "(" | "[" | "{" | "," | ":" | "return" | "=>" | "!" | "?" | "||" | "&&"
                )
            })
        {
            let mut j = i + 1;
            let mut class = false;
            while j < n && !matches!(bytes[j], b'\n' | b'\r') {
                if bytes[j] == b'\\' {
                    j += 2;
                    continue;
                }
                if bytes[j] == b'[' {
                    class = true
                }
                if bytes[j] == b']' {
                    class = false
                }
                if bytes[j] == b'/' && !class {
                    j += 1;
                    while j < n && bytes[j].is_ascii_alphabetic() {
                        j += 1
                    }
                    tokens.push(Token {
                        kind: TokKind::String,
                        text: src[i..j].into(),
                    });
                    i = j;
                    break;
                }
                j += 1;
            }
            if i == j {
                continue;
            }
        }

        // Strings & template literals
        if b == b'"' || b == b'\'' || b == b'`' {
            let quote = b;
            let start = i;
            i += 1;
            let mut template_expr_depth = 0usize;
            while i < n {
                let c = bytes[i];
                if c == b'\\' {
                    i += 2;
                    continue;
                }
                if quote == b'`' {
                    if c == b'$' && i + 1 < n && bytes[i + 1] == b'{' {
                        template_expr_depth += 1;
                        i += 2;
                        continue;
                    }
                    if template_expr_depth > 0 {
                        if c == b'{' {
                            template_expr_depth += 1;
                        } else if c == b'}' {
                            template_expr_depth -= 1;
                        }
                        i += 1;
                        continue;
                    }
                }
                if c == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            tokens.push(Token {
                kind: TokKind::String,
                text: src[start..i.min(n)].to_string(),
            });
            continue;
        }

        // Identifiers
        if b.is_ascii_alphabetic() || b == b'_' || b == b'$' {
            let start = i;
            i += 1;
            while i < n
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$')
            {
                i += 1;
            }
            tokens.push(Token {
                kind: TokKind::Ident,
                text: src[start..i].to_string(),
            });
            continue;
        }

        // Numbers
        if b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < n
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.' || bytes[i] == b'_')
            {
                i += 1;
            }
            tokens.push(Token {
                kind: TokKind::Number,
                text: src[start..i].to_string(),
            });
            continue;
        }

        // Keep adjacent `>` tokens separate: nested generics can close three
        // or more levels at once. JS shifts are emitted verbatim.
        if i + 2 < n {
            let tri = src.get(i..i + 3).unwrap_or_default();
            if matches!(tri, "===" | "!==" | "..." | "??=" | "&&=" | "||=") {
                tokens.push(Token {
                    kind: TokKind::Punct,
                    text: tri.to_string(),
                });
                i += 3;
                continue;
            }
        }
        if i + 1 < n {
            let di = src.get(i..i + 2).unwrap_or_default();
            if matches!(
                di,
                "=>" | "=="
                    | "!="
                    | "<="
                    | ">="
                    | "&&"
                    | "||"
                    | "??"
                    | "?."
                    | "++"
                    | "--"
                    | "+="
                    | "-="
                    | "*="
                    | "/="
            ) {
                tokens.push(Token {
                    kind: TokKind::Punct,
                    text: di.to_string(),
                });
                i += 2;
                continue;
            }
        }

        // Single char (UTF-8 safe)
        let ch = src[i..].chars().next().unwrap();
        let len = ch.len_utf8();
        tokens.push(Token {
            kind: TokKind::Punct,
            text: ch.to_string(),
        });
        i += len;
    }

    tokens
}

fn is_trivia(t: &Token) -> bool {
    matches!(t.kind, TokKind::Whitespace | TokKind::Comment)
}

fn next_sig(tokens: &[Token], mut i: usize) -> Option<usize> {
    while i < tokens.len() {
        if !is_trivia(&tokens[i]) {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn prev_sig(tokens: &[Token], mut i: usize) -> Option<usize> {
    while i > 0 {
        i -= 1;
        if !is_trivia(&tokens[i]) {
            return Some(i);
        }
    }
    None
}

fn is_stmt_start(tokens: &[Token], i: usize) -> bool {
    match prev_sig(tokens, i) {
        None => true,
        Some(p) => {
            let t = tokens[p].text.as_str();
            if matches!(t, ";" | "{" | "}" | "export") {
                return true;
            }
            // Check if there was a newline between prev_sig and i
            tokens[p + 1..i]
                .iter()
                .any(|tk| tk.kind == TokKind::Whitespace && tk.text.contains('\n'))
        }
    }
}

fn is_inside_import_or_export_clause(tokens: &[Token], i: usize) -> bool {
    let mut j = i;
    let mut brace_depth = 0i32;
    while j > 0 {
        j -= 1;
        let t = tokens[j].text.as_str();
        if t == "}" {
            brace_depth += 1;
        } else if t == "{" {
            if brace_depth == 0 {
                if let Some(p) = prev_sig(tokens, j) {
                    return tokens[p].text == "import"
                        || tokens[p].text == "export"
                        || tokens[p].text == ",";
                }
                return false;
            }
            brace_depth -= 1;
        } else if t == ";" {
            return false;
        }
    }
    false
}

fn is_return_type_colon(tokens: &[Token], colon_i: usize) -> bool {
    let Some(prev_i) = prev_sig(tokens, colon_i) else {
        return false;
    };
    if tokens[prev_i].text != ")" {
        return false;
    }
    // Check that after skipping the type expression we hit `=>` or `{`
    let after = skip_type_expr(tokens, colon_i + 1, false);
    if let Some(next_i) = next_sig(tokens, after) {
        return tokens[next_i].text == "=>" || tokens[next_i].text == "{";
    }
    false
}

fn is_param_or_decl_colon(tokens: &[Token], colon_i: usize) -> bool {
    let Some(prev_i) = prev_sig(tokens, colon_i) else {
        return false;
    };
    let prev = &tokens[prev_i];
    // Case A: `const foo: Type = ...` or `let foo: Type = ...` or `var foo: Type`
    if prev.kind == TokKind::Ident
        && let Some(pp) = prev_sig(tokens, prev_i)
        && matches!(tokens[pp].text.as_str(), "const" | "let" | "var")
    {
        return true;
    }
    // Case B: Parameter list `(a: Type, b: Type)` or `({ a }: Type)` or `([a]: Type)`
    // Walk backwards to find enclosing `(` or `{`
    let mut depth_paren = 0i32;
    let mut depth_brace = 0i32;
    let mut depth_bracket = 0i32;
    let mut j = colon_i;
    while j > 0 {
        j -= 1;
        let t = tokens[j].text.as_str();
        match t {
            ")" => depth_paren += 1,
            "(" => {
                if depth_paren == 0 && depth_brace == 0 && depth_bracket == 0 {
                    // We are directly inside `(...)`! Check if this paren list is a function/arrow parameter list.
                    return is_paren_param_list(tokens, j);
                }
                depth_paren -= 1;
            }
            "}" => depth_brace += 1,
            "{" => {
                if depth_brace == 0 {
                    // Directly inside `{...}` — this is an object literal property `{ key: val }`, NOT a TS type annotation!
                    return false;
                }
                depth_brace -= 1;
            }
            "]" => depth_bracket += 1,
            "[" => {
                if depth_bracket == 0 {
                    return false;
                }
                depth_bracket -= 1;
            }
            ";" => return false,
            _ => {}
        }
    }
    false
}

fn is_paren_param_list(tokens: &[Token], open_paren: usize) -> bool {
    // Find matching `)`
    let mut depth = 0i32;
    let mut close = None;
    for (idx, tok) in tokens.iter().enumerate().skip(open_paren) {
        if tok.text == "(" {
            depth += 1;
        } else if tok.text == ")" {
            depth -= 1;
            if depth == 0 {
                close = Some(idx);
                break;
            }
        }
    }
    let Some(close_i) = close else {
        return false;
    };
    let Some(after) = next_sig(tokens, close_i + 1) else {
        return false;
    };
    let after_t = tokens[after].text.as_str();
    if after_t == "=>" || after_t == "{" {
        return true;
    }
    if after_t == ":" {
        // Return type followed by `=>` or `{`
        let after_ret = skip_type_expr(tokens, after + 1, false);
        if let Some(k) = next_sig(tokens, after_ret) {
            return tokens[k].text == "=>" || tokens[k].text == "{";
        }
    }
    false
}

fn skip_statement(tokens: &[Token], mut i: usize) -> usize {
    let mut brace = 0i32;
    while i < tokens.len() {
        let t = tokens[i].text.as_str();
        if t == "{" {
            brace += 1;
        } else if t == "}" {
            brace -= 1;
        } else if t == ";" && brace <= 0 {
            return i + 1;
        } else if brace == 0
            && tokens[i].kind == TokKind::Whitespace
            && tokens[i].text.contains('\n')
            && let Some(prev_i) = prev_sig(tokens, i)
            && tokens[prev_i].kind == TokKind::String
        {
            return i + 1;
        }
        i += 1;
    }
    i
}

fn skip_interface(tokens: &[Token], mut i: usize) -> usize {
    while i < tokens.len() && tokens[i].text != "{" {
        i += 1;
    }
    if i >= tokens.len() {
        return i;
    }
    let mut depth = 0i32;
    while i < tokens.len() {
        if tokens[i].text == "{" {
            depth += 1;
        } else if tokens[i].text == "}" {
            depth -= 1;
            if depth == 0 {
                return i + 1;
            }
        }
        i += 1;
    }
    i
}

fn skip_type_alias(tokens: &[Token], mut i: usize) -> usize {
    // Advance to `=`
    let mut angle = 0i32;
    while i < tokens.len() {
        let t = tokens[i].text.as_str();
        if t == "<" {
            angle += 1;
        } else if t == ">" {
            angle -= 1;
        } else if t == "=" && angle <= 0 {
            i += 1;
            break;
        } else if t == ";" && angle <= 0 {
            return i + 1;
        }
        i += 1;
    }
    let end = skip_type_expr(tokens, i, false);
    if let Some(semi) = next_sig(tokens, end)
        && tokens[semi].text == ";"
    {
        return semi + 1;
    }
    end
}

/// Skip a TypeScript type expression starting at `start`.
/// Stops right before `,`, `)`, `=`, `;`, `{` (when not part of an object type), `=>` (top-level), or newline termination.
fn skip_type_expr(tokens: &[Token], start: usize, allow_stop_at_eq: bool) -> usize {
    let mut i = start;
    let mut angle = 0i32;
    let mut paren = 0i32;
    let mut brace = 0i32;
    let mut bracket = 0i32;
    let mut saw_token = false;

    while i < tokens.len() {
        let tok = &tokens[i];
        if is_trivia(tok) {
            // Check for ASI (newline ends a type alias or `as Type` expression unless continued by `|`, `&`, etc.)
            if saw_token
                && angle == 0
                && paren == 0
                && brace == 0
                && bracket == 0
                && tok.kind == TokKind::Whitespace
                && tok.text.contains('\n')
                && let Some(next_i) = next_sig(tokens, i + 1)
            {
                let nt = tokens[next_i].text.as_str();
                if !matches!(nt, "|" | "&" | "." | "[" | "<" | "?" | ":") {
                    // Also check previous sig wasn't a continuation operator
                    if let Some(prev_i) = prev_sig(tokens, i) {
                        let pt = tokens[prev_i].text.as_str();
                        if !matches!(pt, "|" | "&" | "=" | ":" | "typeof" | "keyof" | "readonly") {
                            return i;
                        }
                    }
                }
            }
            i += 1;
            continue;
        }

        let t = tok.text.as_str();
        if angle == 0 && paren == 0 && brace == 0 && bracket == 0 {
            if matches!(t, "," | ")" | "]" | ";") {
                return i;
            }
            if allow_stop_at_eq && t == "=" {
                return i;
            }
            if t == "=>" {
                // Function type `(a: string) => void` has `(` before, whereas arrow function return type has `=>` after
                return i;
            }
            if t == "{" && saw_token {
                // e.g., `async function foo(): Promise<void> {` — `{` starts the function body!
                return i;
            }
        }

        saw_token = true;
        match t {
            "<" => angle += 1,
            ">" => {
                if angle > 0 {
                    angle -= 1;
                } else {
                    return i;
                }
            }
            "(" => paren += 1,
            ")" => paren -= 1,
            "{" => brace += 1,
            "}" => {
                if brace > 0 {
                    brace -= 1;
                } else {
                    return i;
                }
            }
            "[" => bracket += 1,
            "]" => bracket -= 1,
            _ => {}
        }
        i += 1;
    }
    i
}

fn match_generic_angle(tokens: &[Token], open_lt: usize) -> Option<usize> {
    let mut closing = Vec::new();
    for (i, token) in tokens.iter().enumerate().skip(open_lt) {
        match token.text.as_str() {
            "<" => closing.push(">"),
            "{" => closing.push("}"),
            "[" => closing.push("]"),
            "(" => closing.push(")"),
            // Semicolons can separate object type members, not statements.
            ";" if closing.last() != Some(&"}") => return None,
            end @ (">" | "}" | "]" | ")") => {
                if closing.pop()? != end {
                    return None;
                }
                if closing.is_empty() {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

fn starts_type_parameters(slice: &[Token]) -> bool {
    let mut tokens = slice.iter().filter(|t| !is_trivia(t)).peekable();
    if tokens.peek().is_some_and(|t| t.text == "const") {
        tokens.next();
    }
    tokens.next().is_some_and(|t| t.kind == TokKind::Ident)
        && tokens
            .next()
            .is_none_or(|t| matches!(t.text.as_str(), "extends" | "=" | ","))
}

fn looks_like_type_list(slice: &[Token], attached: bool) -> bool {
    let mut has_type = false;
    let mut significant = slice.iter().filter(|t| !is_trivia(t)).peekable();
    let mut recent = [""; 3];
    let mut braces = 0;
    while let Some(token) = significant.next() {
        let [leader, bracket, previous] = recent;
        let text = token.text.as_str();
        let next = significant.peek().map(|t| t.text.as_str());
        // Standalone literals also occur in spaced comparisons: x < 10 > (0).
        has_type |= token.kind == TokKind::Ident
            || (attached
                && (matches!(token.kind, TokKind::String | TokKind::Number)
                    || matches!(text, "{" | "[")));
        match text {
            "{" => braces += 1,
            "}" => braces -= 1,
            // `[K in ...]` belongs to an object type. `key in obj` in an
            // expression or ordinary index is still a JS operator.
            "in" if braces > 0 && bracket == "[" && matches!(leader, "{" | "readonly") => {}
            "in" | "instanceof"
                if previous == "." || (braces > 0 && matches!(next, Some(":" | "?"))) => {}
            // Mapped types can add/remove readonly and optional modifiers.
            "+" | "-"
                if braces > 0
                    && matches!((previous, next), ("{", Some("readonly")) | ("]", Some("?"))) => {}
            "-" if matches!(
                previous,
                "" | "," | "|" | "&" | "(" | "[" | "<" | ":" | "?" | "=>" | "extends"
            ) && significant
                .peek()
                .is_some_and(|t| t.kind == TokKind::Number) => {}
            "==" | "===" | "&&" | "||" | "??" | "!=" | "!==" | "<=" | ">=" | "+" | "-" | "*"
            | "/" | "%" | "=" | "++" | "--" | "!" | "in" | "instanceof" => return false,
            _ => {}
        }
        recent = [bracket, previous, text];
    }
    has_type
}

/// Convert ESM `import` / `export` statements into CommonJS `require(...)` / `module.exports`.
fn transform_esm_to_cjs(src: &str, current_file: &str, files: &HashMap<String, String>) -> String {
    let tokens = tokenize(src);
    let mut out = String::from("Object.defineProperty(exports, '__esModule', { value: true });\n");
    let mut exports = String::new();
    let mut i = 0;
    while i < tokens.len() {
        let t = &tokens[i];
        if t.kind == TokKind::Ident
            && matches!(t.text.as_str(), "import" | "export")
            && is_stmt_start(&tokens, i)
            && let Some(j) = next_sig(&tokens, i + 1)
        {
            let head = tokens[j].text.as_str();
            if t.text == "import"
                && !matches!(head, "(" | ".")
                && let Some(end) = module_source(&tokens, i)
            {
                let stmt = tokens[i..=end]
                    .iter()
                    .filter(|t| !is_trivia(t))
                    .map(|t| t.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                out.push_str(&rewrite_import(&stmt, current_file, files));
                i = end + 1;
                continue;
            }
            if t.text == "export" {
                if head == "default" {
                    out.push_str("exports.default = ");
                    i = j + 1;
                    continue;
                }
                if matches!(
                    head,
                    "const" | "let" | "var" | "function" | "class" | "async"
                ) {
                    let mut name = next_sig(&tokens, j + 1);
                    if head == "async" {
                        name = name.and_then(|k| next_sig(&tokens, k + 1));
                    }
                    if let Some(k) = name {
                        let key = &tokens[k].text;
                        exports.push_str(&format!("\nexports.{key} = {key};"));
                    }
                    i = j;
                    continue;
                }
                if matches!(head, "{" | "*") {
                    let close = if head == "*" {
                        Some(j)
                    } else {
                        (j + 1..tokens.len()).find(|k| tokens[*k].text == "}")
                    };
                    if let Some(close) = close {
                        let mut end = close;
                        let mut prefix = String::new();
                        if let Some(from) = next_sig(&tokens, close + 1)
                            && tokens[from].text == "from"
                            && let Some(k) = next_sig(&tokens, from + 1)
                            && let Some(spec) = extract_quoted(&tokens[k].text)
                        {
                            let target = resolve_spec_path(current_file, &spec, files);
                            prefix =
                                format!("require({}).", serde_json::to_string(&target).unwrap());
                            end = k;
                        }
                        if head == "*" && !prefix.is_empty() {
                            let req = prefix.trim_end_matches('.');
                            out.push_str(&format!("for (const k of Object.keys({req})) if (k !== 'default') exports[k]={req}[k];"));
                        } else if head == "{" {
                            for item in tokens[j + 1..close].split(|t| t.text == ",") {
                                let words =
                                    item.iter().filter(|t| !is_trivia(t)).collect::<Vec<_>>();
                                if let (Some(first), Some(last)) = (words.first(), words.last()) {
                                    exports.push_str(&format!(
                                        "\nexports.{} = {prefix}{};",
                                        last.text, first.text
                                    ));
                                }
                            }
                        }
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        out.push_str(&t.text);
        i += 1;
    }
    out.push_str(&exports);
    out
}
fn rewrite_import(stmt: &str, current_file: &str, files: &HashMap<String, String>) -> String {
    let trimmed = stmt.trim().trim_end_matches(';').trim();
    let Some(body) = trimmed.strip_prefix("import") else {
        return stmt.to_string();
    };
    let body = body.trim();

    // Side-effect import: `import "./foo"`
    if (body.starts_with('"') || body.starts_with('\''))
        && let Some(spec) = extract_quoted(body)
    {
        let resolved = resolve_spec_path(current_file, &spec, files);
        return format!("require({});", serde_json::to_string(&resolved).unwrap());
    }

    let Some(from_idx) = body.rfind(" from ") else {
        return format!("// skipped import: {trimmed}");
    };
    let clause = body[..from_idx].trim();
    let spec_raw = body[from_idx + 6..].trim();
    let Some(spec) = extract_quoted(spec_raw) else {
        return format!("// skipped import: {trimmed}");
    };
    let resolved = resolve_spec_path(current_file, &spec, files);
    let req = format!("require({})", serde_json::to_string(&resolved).unwrap());

    // `import * as foo from "..."`
    if let Some(rest) = clause.strip_prefix("* as ") {
        return format!("const {} = {};", rest.trim(), req);
    }

    // `import { a, b as c } from "..."`
    if clause.starts_with('{') && clause.ends_with('}') {
        let inner = &clause[1..clause.len() - 1];
        let bindings = rewrite_destructured_bindings(inner);
        return format!("const {{ {} }} = {};", bindings, req);
    }

    // `import def, { a, b } from "..."`
    if let Some(comma) = clause.find(',') {
        let def = clause[..comma].trim();
        let rest = clause[comma + 1..].trim();
        let mut out = format!(
            "const __mod_{def} = {req}; const {def} = __mod_{def}.__esModule ? __mod_{def}.default : __mod_{def};"
        );
        if rest.starts_with('{') && rest.ends_with('}') {
            let bindings = rewrite_destructured_bindings(&rest[1..rest.len() - 1]);
            out.push_str(&format!(" const {{ {bindings} }} = __mod_{def};"));
        }
        return out;
    }

    // `import def from "..."`
    format!(
        "const __mod_{clause} = {req}; const {clause} = __mod_{clause}.__esModule ? __mod_{clause}.default : __mod_{clause};"
    )
}

fn rewrite_destructured_bindings(inner: &str) -> String {
    let mut parts = Vec::new();
    for item in inner.split(',') {
        let t = item.trim();
        if t.is_empty() {
            continue;
        }
        if let Some((orig, alias)) = t.split_once(" as ") {
            parts.push(format!("{}: {}", orig.trim(), alias.trim()));
        } else {
            parts.push(t.to_string());
        }
    }
    parts.join(", ")
}

fn resolve_spec_path(current_file: &str, spec: &str, files: &HashMap<String, String>) -> String {
    resolve_relative(current_file, spec, files).unwrap_or_else(|| spec.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_js_operators_and_strips_ts_assertions() {
        for source in [
            "return !(a && b)",
            "await !(x)",
            "x\n!(y)",
            "throw !(a)",
            "if (x < 10 && y > (0)) {}",
            "const ok = a < b && c > (d)",
            "a < b + c > (d)",
        ] {
            assert_eq!(strip_typescript(source), source);
        }
        assert_eq!(strip_typescript("fn<T, U>(obj!.value)"), "fn(obj.value)");
        for (source, expected) in [
            ("identity<42>(42)", "identity(42)"),
            (r#"identity<"ok">("ok")"#, r#"identity("ok")"#),
            ("choose<'a' | 'b', 0>('a', 0)", "choose('a', 0)"),
            ("x < 10 > (0)", "x < 10 > (0)"),
        ] {
            assert_eq!(strip_typescript(source), expected);
        }
    }

    #[test]
    fn distinguishes_nested_type_syntax_from_comparisons() {
        for call in [
            "fn<{ [K in keyof T]: T[K] }>(obj)",
            "fn<{ -readonly [K /* key */ in keyof T as K]-?: T[K]; }>(obj)",
            "fn<Partial<Record<string, { [K in keyof T]: T[K] }>>>(obj)",
            "fn<{ in: string; instanceof?: number }>(obj)",
            "fn<-1 | 0>(obj)",
            "fn<{}>(obj)",
        ] {
            assert_eq!(strip_typescript(call), "fn(obj)", "{call}");
        }
        for js in [
            "a < key in obj > (x)",
            "a < (key in obj) > (x)",
            "a < arr[key in obj] > (x)",
            "a < n - 1 > (x)",
            "a < (b && c) > (d)",
            "a < b instanceof C > (d)",
            "bits >>> 2",
        ] {
            assert_eq!(strip_typescript(js), js);
        }
    }

    #[test]
    fn strips_defaulted_generic_declarations_not_assignments() {
        for (source, expected) in [
            (
                "function id<T = string>(x: T) { return x }",
                "function id(x) { return x }",
            ),
            (
                "async function id<T extends string = 'ok', U = T>(x: U) { return x }",
                "async function id(x) { return x }",
            ),
            (
                "const obj = { id<T = number>(x: T) { return x } };",
                "const obj = { id(x) { return x } };",
            ),
            (
                "const id = <T = string>(x: T) => x;",
                "const id = (x) => x;",
            ),
        ] {
            assert_eq!(strip_typescript(source), expected);
        }
        let js = "const less = a < b, more = c > (d);";
        assert_eq!(strip_typescript(js), js);
    }

    #[test]
    fn modules_compile_as_independent_function_bodies() {
        let bundle = bundle_app_source(&[SourceFile {
            path: "index.ts".into(),
            content: "export default 42".into(),
        }])
        .unwrap();
        assert!(bundle.contains("new Function("));
        let rt = rquickjs::Runtime::new().unwrap();
        let ctx = rquickjs::Context::full(&rt).unwrap();
        ctx.with(|ctx| {
            let result: i32 = ctx
                .eval(format!("const __apps_sdk={{}}; {bundle}"))
                .unwrap();
            assert_eq!(result, 42);
        });
    }

    #[test]
    fn strips_executor_ts_app() {
        let ts = r#"
import {
  query,
  type QueryContext,
  array,
  decodeJson,
  defineApp,
  defineProvider,
  object,
  secrets,
  string,
  router,
} from "apps";

const vercel = defineProvider({
  name: "Vercel",
  hosts: ["api.vercel.com"],
  auth: {
    apiKey: secrets({
      label: "API token",
      fields: object({ token: string({ minLength: 1 }) }),
    }),
  },
});

const requirements = { user: { accounts: { vercel } } };
type Context = QueryContext<typeof requirements>;
interface ProjectItem {
  id: string;
  name: string;
}
const Projects = object({ projects: array(object({ id: string(), name: string() })) });
const listProjects = query(
  { description: "List projects", input: object({ limit: string().optional() }) },
  async (ctx: Context, { limit }: { limit?: string }): Promise<{ ok: boolean }> => {
    const response = await ctx.fetch("https://api.vercel.com/v9/projects?limit=10", {
      headers: { Authorization: `Bearer ${ctx.user.accounts.vercel.fields.token}` },
    });
    return { ok: true } as const;
  },
);

export default defineApp(requirements, { tools: router({ listProjects }) });
"#;
        let bundled = bundle_app_source(&[SourceFile {
            path: "index.ts".into(),
            content: ts.into(),
        }])
        .unwrap();
        assert!(!bundled.contains("type QueryContext"));
        assert!(!bundled.contains("interface ProjectItem"));
        assert!(!bundled.contains("type Context ="));
        assert!(!bundled.contains(": Context"));
        assert!(!bundled.contains("as const"));
        assert!(bundled.contains("defineApp"));
    }
}
