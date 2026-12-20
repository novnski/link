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
    out.push_str("  const __modules = {};\n");
    out.push_str("  const __cache = {};\n");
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
        let js = transpile_ts_module(src, mod_path)?;
        out.push_str(&format!(
            "  __modules[{}] = function(module, exports, require) {{\n{}\n  }};\n",
            serde_json::to_string(mod_path).unwrap(),
            js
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

fn resolve_relative(from_file: &str, spec: &str, files: &HashMap<String, String>) -> Option<String> {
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
    for c in candidates {
        if files.contains_key(&c) {
            return Some(c);
        }
    }
    None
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

fn extract_import_specifiers(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in src.lines() {
        let t = line.trim();
        if t.starts_with("import ") || t.starts_with("export ") {
            if let Some(from_idx) = t.find(" from ") {
                let rest = t[from_idx + 6..].trim();
                if let Some(spec) = extract_quoted(rest) {
                    out.push(spec);
                }
            }
        }
    }
    out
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
    let cjs = transform_esm_to_cjs(&stripped, current_file);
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

        // 1. Skip `import type ...;`
        if tok.kind == TokKind::Ident && tok.text == "import" {
            if let Some(next_i) = next_sig(&tokens, i + 1) {
                if tokens[next_i].kind == TokKind::Ident && tokens[next_i].text == "type" {
                    // Check if it's `import type { ... } from ...;` or `import type Foo from ...;`
                    if let Some(after) = next_sig(&tokens, next_i + 1) {
                        if tokens[after].text != "from" && tokens[after].text != "," {
                            i = skip_statement(&tokens, i);
                            continue;
                        }
                    }
                }
            }
        }

        // 2. Skip `export type ...;` or `export interface ... { ... }`
        if tok.kind == TokKind::Ident && tok.text == "export" {
            if let Some(next_i) = next_sig(&tokens, i + 1) {
                if tokens[next_i].kind == TokKind::Ident
                    && (tokens[next_i].text == "type" || tokens[next_i].text == "interface")
                {
                    if let Some(after) = next_sig(&tokens, next_i + 1) {
                        if tokens[after].kind == TokKind::Ident || tokens[after].text == "{" {
                            if tokens[next_i].text == "interface" {
                                i = skip_interface(&tokens, next_i);
                            } else {
                                i = skip_type_alias(&tokens, next_i);
                            }
                            continue;
                        }
                    }
                }
            }
        }

        // 3. Skip top-level or statement `interface Foo ... { ... }`
        if tok.kind == TokKind::Ident && tok.text == "interface" && is_stmt_start(&tokens, i) {
            if let Some(next_i) = next_sig(&tokens, i + 1) {
                if tokens[next_i].kind == TokKind::Ident {
                    i = skip_interface(&tokens, i);
                    continue;
                }
            }
        }

        // 4. Skip `type Foo = ...;` or `type Foo<T> = ...;`
        if tok.kind == TokKind::Ident && tok.text == "type" && is_stmt_start(&tokens, i) {
            if let Some(name_i) = next_sig(&tokens, i + 1) {
                if tokens[name_i].kind == TokKind::Ident {
                    if let Some(eq_or_lt) = next_sig(&tokens, name_i + 1) {
                        if tokens[eq_or_lt].text == "=" || tokens[eq_or_lt].text == "<" {
                            i = skip_type_alias(&tokens, i);
                            continue;
                        }
                    }
                }
            }
        }

        // 5. Strip `type` inside named import braces: `import { type QueryContext, query } from "apps"`
        if tok.kind == TokKind::Ident && tok.text == "type" {
            if let Some(prev_i) = prev_sig(&tokens, i) {
                if tokens[prev_i].text == "{" || tokens[prev_i].text == "," {
                    if let Some(next_i) = next_sig(&tokens, i + 1) {
                        if tokens[next_i].kind == TokKind::Ident
                            && tokens[next_i].text != ":"
                            && tokens[next_i].text != ","
                            && tokens[next_i].text != "}"
                        {
                            // Check we are inside an import/export clause by looking backwards for `import` or `export`
                            if is_inside_import_or_export_clause(&tokens, i) {
                                // Skip `type Name` (and optional `as Alias`) plus trailing comma
                                let mut j = next_i + 1;
                                if let Some(as_i) = next_sig(&tokens, j) {
                                    if tokens[as_i].text == "as" {
                                        if let Some(alias_i) = next_sig(&tokens, as_i + 1) {
                                            j = alias_i + 1;
                                        }
                                    }
                                }
                                if let Some(comma_i) = next_sig(&tokens, j) {
                                    if tokens[comma_i].text == "," {
                                        j = comma_i + 1;
                                    }
                                }
                                i = j;
                                continue;
                            }
                        }
                    }
                }
            }
        }

        // 6. Strip `as Type` / `as const` / `satisfies Type`
        if tok.kind == TokKind::Ident && (tok.text == "as" || tok.text == "satisfies") {
            if !is_inside_import_or_export_clause(&tokens, i) {
                if let Some(prev_i) = prev_sig(&tokens, i) {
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
            }
        }

        // 7. Strip `readonly` modifier in parameter / property contexts (not variable names)
        if tok.kind == TokKind::Ident && tok.text == "readonly" {
            if let Some(next_i) = next_sig(&tokens, i + 1) {
                if tokens[next_i].kind == TokKind::Ident
                    && tokens[next_i].text != ":"
                    && tokens[next_i].text != "="
                    && tokens[next_i].text != ","
                    && tokens[next_i].text != ")"
                {
                    i += 1;
                    continue;
                }
            }
        }

        // 8. Track ternary `?`
        if tok.text == "?" {
            // Check if it's an optional parameter `foo?: Type` inside parens
            if let Some(next_i) = next_sig(&tokens, i + 1) {
                if tokens[next_i].text == ":" {
                    if let Some(prev_i) = prev_sig(&tokens, i) {
                        if tokens[prev_i].kind == TokKind::Ident && is_param_or_decl_colon(&tokens, next_i) {
                            // Strip `?` and `: Type`
                            i = skip_type_expr(&tokens, next_i + 1, true);
                            continue;
                        }
                    }
                }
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

        // 10. Strip generic type arguments on calls like `router<Ctx, Mut>({ ... })` or `fn<T>(...)`
        //     and generic parameter lists on functions `function foo<T>(...)`
        if tok.text == "<" {
            if let Some(end_i) = match_generic_angle(&tokens, i) {
                // Only strip if followed by `(` (generic call or generic function declaration)
                if let Some(after) = next_sig(&tokens, end_i) {
                    if tokens[after].text == "(" {
                        // Make sure preceding token is an identifier (not a comparison like `a < (b)`)
                        if let Some(prev_i) = prev_sig(&tokens, i) {
                            let prev = &tokens[prev_i];
                            if prev.kind == TokKind::Ident
                                && prev.text != "return"
                                && prev.text != "if"
                                && prev.text != "while"
                                && looks_like_type_list(&tokens[i + 1..end_i - 1])
                            {
                                i = end_i;
                                continue;
                            }
                        }
                    }
                }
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
            if i + 1 < n {
                i += 2;
            }
            tokens.push(Token {
                kind: TokKind::Comment,
                text: src[start..i].to_string(),
            });
            continue;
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
            while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$')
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

        // Multi-char punctuators
        if i + 2 < n {
            let tri = &src[i..i + 3];
            if matches!(tri, "===" | "!==" | "..." | ">>>" | "??=" | "&&=" | "||=") {
                tokens.push(Token {
                    kind: TokKind::Punct,
                    text: tri.to_string(),
                });
                i += 3;
                continue;
            }
        }
        if i + 1 < n {
            let di = &src[i..i + 2];
            if matches!(
                di,
                "=>" | "==" | "!=" | "<=" | ">=" | "&&" | "||" | "??" | "?." | "++" | "--" | "+=" | "-=" | "*=" | "/="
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
    if prev.kind == TokKind::Ident {
        if let Some(pp) = prev_sig(tokens, prev_i) {
            if matches!(tokens[pp].text.as_str(), "const" | "let" | "var") {
                return true;
            }
        }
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
        {
            if let Some(prev_i) = prev_sig(tokens, i) {
                if tokens[prev_i].kind == TokKind::String {
                    return i + 1;
                }
            }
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
    if let Some(semi) = next_sig(tokens, end) {
        if tokens[semi].text == ";" {
            return semi + 1;
        }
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
            {
                if let Some(next_i) = next_sig(tokens, i + 1) {
                    let nt = tokens[next_i].text.as_str();
                    if !matches!(nt, "|" | "&" | "." | "[" | "<" | "?" | ":") {
                        // Also check previous sig wasn't a continuation operator
                        if let Some(prev_i) = prev_sig(tokens, i) {
                            let pt = tokens[prev_i].text.as_str();
                            if !matches!(pt, "|" | "&" | "=" | ":" | "typeof" | "keyof" | "readonly")
                            {
                                return i;
                            }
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
    let mut depth = 0i32;
    let mut i = open_lt;
    while i < tokens.len() {
        let t = tokens[i].text.as_str();
        if t == "<" {
            depth += 1;
        } else if t == ">" {
            depth -= 1;
            if depth == 0 {
                return Some(i + 1);
            }
        } else if t == ";" || t == "{" && depth == 0 {
            return None;
        }
        i += 1;
    }
    None
}

fn looks_like_type_list(slice: &[Token]) -> bool {
    if slice.is_empty() {
        return false;
    }
    for tok in slice {
        if tok.text == ";" || tok.text == "==" || tok.text == "===" {
            return false;
        }
    }
    true
}

/// Convert ESM `import` / `export` statements into CommonJS `require(...)` / `module.exports`.
fn transform_esm_to_cjs(src: &str, current_file: &str) -> String {
    let mut out = String::with_capacity(src.len() + 128);
    out.push_str("Object.defineProperty(exports, '__esModule', { value: true });\n");

    let chars: Vec<char> = src.chars().collect();
    let n = chars.len();
    let mut i = 0;

    while i < n {
        // Look at line/statement starts
        let line_start = i;
        while i < n && (chars[i] == ' ' || chars[i] == '\t') {
            out.push(chars[i]);
            i += 1;
        }

        let rest: String = chars[i..].iter().collect();

        if rest.starts_with("import ") || rest.starts_with("import{") || rest.starts_with("import\"") || rest.starts_with("import'") {
            let (stmt, consumed) = read_import_or_export_stmt(&rest);
            let rewritten = rewrite_import(&stmt, current_file);
            out.push_str(&rewritten);
            out.push('\n');
            i += consumed;
            continue;
        }

        if rest.starts_with("export default ") {
            out.push_str("exports.default = ");
            i += "export default ".len();
            continue;
        }

        if rest.starts_with("export const ")
            || rest.starts_with("export let ")
            || rest.starts_with("export var ")
            || rest.starts_with("export async function ")
            || rest.starts_with("export function ")
        {
            // Emit declaration and also record export name
            let after_export = &rest["export ".len()..];
            if let Some(name) = extract_decl_name(after_export) {
                let (decl, consumed) = read_until_newline_or_semi(&rest["export ".len()..]);
                out.push_str(&decl);
                // If it's a single-line decl or function, append export after; simpler: keep var in scope and export at end or inline
                // Better: just collect exported names and append `exports.X = X;` at module end!
                let _ = (name, consumed);
            }
            // Actually handle cleanly: strip `export ` and collect the name to export at bottom!
            if let Some(name) = extract_decl_name(after_export) {
                // We'll push a marker and resolve below—even cleaner: do a two-pass collection!
                let _ = name;
            }
            // Skip `export ` keyword here and we'll do named-export appending cleanly via pass below
            i += "export ".len();
            continue;
        }

        // Copy until next newline
        let _ = line_start;
        while i < n {
            let c = chars[i];
            out.push(c);
            i += 1;
            if c == '\n' {
                break;
            }
        }
    }

    // Collect any `export const/let/var/function <name>` names from `src` and attach to `exports`
    let mut exported_names = Vec::new();
    for line in src.lines() {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("export ") {
            if !rest.starts_with("default ") && !rest.starts_with('{') && !rest.starts_with('*') {
                if let Some(name) = extract_decl_name(rest) {
                    exported_names.push(name);
                }
            }
        }
    }
    for name in exported_names {
        out.push_str(&format!(
            "\nif (typeof {name} !== 'undefined') exports.{name} = {name};"
        ));
    }

    // Also rewrite `export { a, b }` lines
    let mut final_out = String::with_capacity(out.len());
    for line in out.lines() {
        let t = line.trim();
        if t.starts_with("export {") && t.contains('}') && !t.contains(" from ") {
            if let (Some(open), Some(close)) = (t.find('{'), t.find('}')) {
                let inner = &t[open + 1..close];
                for part in inner.split(',') {
                    let p = part.trim();
                    if p.is_empty() {
                        continue;
                    }
                    if let Some((local, alias)) = p.split_once(" as ") {
                        final_out.push_str(&format!(
                            "exports.{} = {};\n",
                            alias.trim(),
                            local.trim()
                        ));
                    } else {
                        final_out.push_str(&format!("exports.{p} = {p};\n"));
                    }
                }
                continue;
            }
        }
        final_out.push_str(line);
        final_out.push('\n');
    }

    final_out
}

fn read_import_or_export_stmt(s: &str) -> (String, usize) {
    let mut i = 0;
    let bytes = s.as_bytes();
    let n = bytes.len();
    let mut in_quote: Option<u8> = None;
    let mut saw_from = false;
    while i < n {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                in_quote = None;
                i += 1;
                if saw_from {
                    // consume optional semicolon and newline
                    while i < n && (bytes[i] == b' ' || bytes[i] == b';') {
                        i += 1;
                    }
                    if i < n && bytes[i] == b'\n' {
                        i += 1;
                    }
                    break;
                }
                continue;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_quote = Some(b);
            i += 1;
            continue;
        }
        if s[i..].starts_with("from ") || s[i..].starts_with("from\"") || s[i..].starts_with("from'") {
            saw_from = true;
        }
        if b == b';' {
            i += 1;
            if i < n && bytes[i] == b'\n' {
                i += 1;
            }
            break;
        }
        i += 1;
    }
    (s[..i].to_string(), i)
}

fn rewrite_import(stmt: &str, current_file: &str) -> String {
    let trimmed = stmt.trim().trim_end_matches(';').trim();
    let Some(body) = trimmed.strip_prefix("import") else {
        return stmt.to_string();
    };
    let body = body.trim();

    // Side-effect import: `import "./foo"`
    if body.starts_with('"') || body.starts_with('\'') {
        if let Some(spec) = extract_quoted(body) {
            let resolved = resolve_spec_path(current_file, &spec);
            return format!("require({});", serde_json::to_string(&resolved).unwrap());
        }
    }

    let Some(from_idx) = body.rfind(" from ") else {
        return format!("// skipped import: {trimmed}");
    };
    let clause = body[..from_idx].trim();
    let spec_raw = body[from_idx + 6..].trim();
    let Some(spec) = extract_quoted(spec_raw) else {
        return format!("// skipped import: {trimmed}");
    };
    let resolved = resolve_spec_path(current_file, &spec);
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
        let mut out = format!("const __mod_{def} = {req}; const {def} = __mod_{def}.__esModule ? __mod_{def}.default : __mod_{def};");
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

fn resolve_spec_path(current_file: &str, spec: &str) -> String {
    if !spec.starts_with('.') {
        return spec.to_string();
    }
    let dir = match current_file.rfind('/') {
        Some(idx) => &current_file[..idx],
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
    let joined = parts.join("/");
    if joined.ends_with(".ts") || joined.ends_with(".js") {
        joined
    } else {
        format!("{joined}.ts")
    }
}

fn extract_decl_name(after_export: &str) -> Option<String> {
    let rest = after_export
        .strip_prefix("const ")
        .or_else(|| after_export.strip_prefix("let "))
        .or_else(|| after_export.strip_prefix("var "))
        .or_else(|| after_export.strip_prefix("async function "))
        .or_else(|| after_export.strip_prefix("function "))?;
    let name: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$')
        .collect();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

fn read_until_newline_or_semi(s: &str) -> (String, usize) {
    let idx = s.find('\n').unwrap_or(s.len());
    (s[..idx].to_string(), idx)
}

#[cfg(test)]
mod tests {
    use super::*;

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
