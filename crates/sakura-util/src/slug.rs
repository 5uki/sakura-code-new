//! Slug generation — lossy ASCII simplification of a free-form string.
//!
//! Filled in Phase 1 (`sakura-task::slugify`). This is a placeholder
//! that lowercases, trims, and replaces non-alphanumeric runs with `-`.

/// Produce a lowercase hyphen-delimited slug from `input`.
#[must_use]
pub fn slugify(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_dash = true;
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_basic() {
        assert_eq!(slugify("Hello World"), "hello-world");
        assert_eq!(slugify("  fix: bug #42  "), "fix-bug-42");
        assert_eq!(slugify("你好-world"), "world");
        assert_eq!(slugify(""), "");
        assert_eq!(slugify("---"), "");
    }
}
