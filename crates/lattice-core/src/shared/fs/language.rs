//! The name a file's language goes by, from its path alone.
//!
//! The viewer colours a file by this name and a prompt fences its text with
//! it, so every feature that shows file contents (Explorer's folders, Review's
//! diffs) labels a file the same way. The viewer maps each name to a grammar
//! in `src/lib/code/languages.ts`; a name it does not know reads as plain text.

/// A language name for the viewer and the prompt's code fences.
pub fn language_for(path: &str) -> Option<String> {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name {
        "Dockerfile" => return Some("dockerfile".to_string()),
        "Makefile" | "makefile" | "GNUmakefile" => return Some("makefile".to_string()),
        _ => {}
    }
    let extension = name.rsplit_once('.')?.1.to_ascii_lowercase();
    let language = match extension.as_str() {
        "rs" => Some("rust"),
        "ts" | "mts" | "cts" => Some("typescript"),
        "tsx" => Some("tsx"),
        "js" | "mjs" | "cjs" => Some("javascript"),
        "jsx" => Some("jsx"),
        "py" | "pyi" => Some("python"),
        "go" => Some("go"),
        "java" => Some("java"),
        "kt" | "kts" => Some("kotlin"),
        "swift" => Some("swift"),
        "c" | "h" => Some("c"),
        "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" => Some("cpp"),
        "cs" => Some("csharp"),
        "rb" => Some("ruby"),
        "php" => Some("php"),
        "sh" | "bash" | "zsh" => Some("shell"),
        "json" | "jsonc" => Some("json"),
        "toml" => Some("toml"),
        "yaml" | "yml" => Some("yaml"),
        "md" | "markdown" | "mdx" => Some("markdown"),
        "html" | "htm" => Some("html"),
        "css" => Some("css"),
        "scss" | "sass" => Some("scss"),
        "sql" => Some("sql"),
        "xml" | "svg" | "plist" => Some("xml"),
        "lua" => Some("lua"),
        "dart" => Some("dart"),
        "zig" => Some("zig"),
        "ex" | "exs" => Some("elixir"),
        "hs" => Some("haskell"),
        "scala" => Some("scala"),
        "r" => Some("r"),
        "vue" => Some("vue"),
        "svelte" => Some("svelte"),
        _ => None,
    };
    language.map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every extension the table knows, beside the name it answers with.
    const BY_EXTENSION: &[(&str, &str)] = &[
        ("rs", "rust"),
        ("ts", "typescript"),
        ("mts", "typescript"),
        ("cts", "typescript"),
        ("tsx", "tsx"),
        ("js", "javascript"),
        ("mjs", "javascript"),
        ("cjs", "javascript"),
        ("jsx", "jsx"),
        ("py", "python"),
        ("pyi", "python"),
        ("go", "go"),
        ("java", "java"),
        ("kt", "kotlin"),
        ("kts", "kotlin"),
        ("swift", "swift"),
        ("c", "c"),
        ("h", "c"),
        ("cc", "cpp"),
        ("cpp", "cpp"),
        ("cxx", "cpp"),
        ("hpp", "cpp"),
        ("hh", "cpp"),
        ("hxx", "cpp"),
        ("cs", "csharp"),
        ("rb", "ruby"),
        ("php", "php"),
        ("sh", "shell"),
        ("bash", "shell"),
        ("zsh", "shell"),
        ("json", "json"),
        ("jsonc", "json"),
        ("toml", "toml"),
        ("yaml", "yaml"),
        ("yml", "yaml"),
        ("md", "markdown"),
        ("markdown", "markdown"),
        ("mdx", "markdown"),
        ("html", "html"),
        ("htm", "html"),
        ("css", "css"),
        ("scss", "scss"),
        ("sass", "scss"),
        ("sql", "sql"),
        ("xml", "xml"),
        ("svg", "xml"),
        ("plist", "xml"),
        ("lua", "lua"),
        ("dart", "dart"),
        ("zig", "zig"),
        ("ex", "elixir"),
        ("exs", "elixir"),
        ("hs", "haskell"),
        ("scala", "scala"),
        ("r", "r"),
        ("vue", "vue"),
        ("svelte", "svelte"),
    ];

    #[test]
    fn every_extension_in_the_table_names_its_language() {
        for (extension, language) in BY_EXTENSION {
            assert_eq!(
                language_for(&format!("file.{extension}")).as_deref(),
                Some(*language),
                ".{extension}"
            );
        }
    }

    #[test]
    fn the_names_are_the_ones_the_viewer_expects() {
        let mut names: Vec<&str> = BY_EXTENSION.iter().map(|(_, language)| *language).collect();
        names.extend(["dockerfile", "makefile"]);
        names.sort_unstable();
        names.dedup();

        // The viewer's `BACKEND_IDS` in `src/lib/code/__tests__/languages.test.ts`.
        assert_eq!(
            names,
            [
                "c",
                "cpp",
                "csharp",
                "css",
                "dart",
                "dockerfile",
                "elixir",
                "go",
                "haskell",
                "html",
                "java",
                "javascript",
                "json",
                "jsx",
                "kotlin",
                "lua",
                "makefile",
                "markdown",
                "php",
                "python",
                "r",
                "ruby",
                "rust",
                "scala",
                "scss",
                "shell",
                "sql",
                "svelte",
                "swift",
                "toml",
                "tsx",
                "typescript",
                "vue",
                "xml",
                "yaml",
                "zig",
            ]
        );
    }

    #[test]
    fn the_extension_is_read_in_any_case_from_the_last_name() {
        assert_eq!(language_for("src/Main.RS").as_deref(), Some("rust"));
        assert_eq!(language_for("src/lib/util.rs").as_deref(), Some("rust"));
        assert_eq!(language_for("archive.tar.json").as_deref(), Some("json"));
        // A dot in a folder's name is not an extension.
        assert_eq!(language_for("v1.rs/README"), None);
        assert_eq!(language_for("v1.rs/README.md").as_deref(), Some("markdown"));
    }

    #[test]
    fn a_whole_file_name_decides_before_any_extension() {
        for (path, language) in [
            ("Dockerfile", "dockerfile"),
            ("services/api/Dockerfile", "dockerfile"),
            ("Makefile", "makefile"),
            ("makefile", "makefile"),
            ("build/GNUmakefile", "makefile"),
        ] {
            assert_eq!(language_for(path).as_deref(), Some(language), "{path}");
        }
    }

    #[test]
    fn a_file_with_no_known_language_has_none() {
        for path in [
            "LICENSE",
            "notes.txt",
            "photo.png",
            "Cargo.lock",
            ".gitignore",
            "trailing.",
            "",
        ] {
            assert_eq!(language_for(path), None, "{path:?}");
        }
    }
}
