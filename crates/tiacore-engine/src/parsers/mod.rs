pub mod bun_report;
mod js_lexer;
pub mod k6_imports;
pub mod playwright_imports;
pub mod source_maps;

#[cfg(test)]
mod tests {
    use super::{k6_imports, playwright_imports};

    #[test]
    fn shared_lexer_preserves_runner_specific_import_policies() {
        let source = r#"import type { T } from './types'; import './\x61.js';"#;
        assert_eq!(
            playwright_imports::module_specifiers(source),
            ["./types", "./a.js"]
        );
        assert_eq!(k6_imports::specifiers(source).unwrap(), ["./a.js"]);

        let malformed = "const broken = /unterminated\nimport './still-visible.js'";
        assert_eq!(
            playwright_imports::module_specifiers(malformed),
            ["./still-visible.js"]
        );
        assert_eq!(k6_imports::specifiers(malformed), None);
    }
}
