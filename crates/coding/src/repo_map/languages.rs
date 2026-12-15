//! Language table for the repo map: tree-sitter grammar per language and
//! which node kinds become symbols. Rarely used grammars sit behind the
//! `extra-languages` feature so lean builds (the server) do not link them.

use tree_sitter::Language;

pub(super) struct LanguageSpec {
    pub(super) name: &'static str,
    aliases: &'static [&'static str],
    pub(super) extensions: &'static [&'static str],
    pub(super) filenames: &'static [&'static str],
    grammar: fn() -> Language,
    symbol_kinds: &'static [KindMap],
    parent_kinds: &'static [&'static str],
}

impl LanguageSpec {
    pub(super) fn language(&self) -> Language {
        (self.grammar)()
    }

    pub(super) fn matches_filter(&self, filter: &str) -> bool {
        self.name == filter || self.aliases.contains(&filter)
    }

    pub(super) fn symbol_kind(&self, node_kind: &str) -> Option<&'static str> {
        self.symbol_kinds
            .iter()
            .find(|kind| kind.node == node_kind)
            .map(|kind| kind.kind)
    }

    pub(super) fn is_parent_kind(&self, node_kind: &str) -> bool {
        self.parent_kinds.contains(&node_kind)
    }
}

struct KindMap {
    node: &'static str,
    kind: &'static str,
}

const fn kind(node: &'static str, kind: &'static str) -> KindMap {
    KindMap { node, kind }
}

fn rust_language() -> Language {
    tree_sitter_rust::LANGUAGE.into()
}

fn python_language() -> Language {
    tree_sitter_python::LANGUAGE.into()
}

fn javascript_language() -> Language {
    tree_sitter_javascript::LANGUAGE.into()
}

fn typescript_language() -> Language {
    tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
}

fn tsx_language() -> Language {
    tree_sitter_typescript::LANGUAGE_TSX.into()
}

#[cfg(feature = "extra-languages")]
fn csharp_language() -> Language {
    tree_sitter_c_sharp::LANGUAGE.into()
}

fn go_language() -> Language {
    tree_sitter_go::LANGUAGE.into()
}

#[cfg(feature = "extra-languages")]
fn zig_language() -> Language {
    tree_sitter_zig::LANGUAGE.into()
}

fn css_language() -> Language {
    tree_sitter_css::LANGUAGE.into()
}

fn html_language() -> Language {
    tree_sitter_html::LANGUAGE.into()
}

fn bash_language() -> Language {
    tree_sitter_bash::LANGUAGE.into()
}

#[cfg(feature = "extra-languages")]
fn sql_language() -> Language {
    tree_sitter_sequel::LANGUAGE.into()
}

fn java_language() -> Language {
    tree_sitter_java::LANGUAGE.into()
}

fn c_language() -> Language {
    tree_sitter_c::LANGUAGE.into()
}

fn cpp_language() -> Language {
    tree_sitter_cpp::LANGUAGE.into()
}

#[cfg(feature = "extra-languages")]
fn php_language() -> Language {
    tree_sitter_php::LANGUAGE_PHP.into()
}

#[cfg(feature = "extra-languages")]
fn ruby_language() -> Language {
    tree_sitter_ruby::LANGUAGE.into()
}

#[cfg(feature = "extra-languages")]
fn kotlin_language() -> Language {
    tree_sitter_kotlin_ng::LANGUAGE.into()
}

#[cfg(feature = "extra-languages")]
fn scala_language() -> Language {
    tree_sitter_scala::LANGUAGE.into()
}

const RUST_KINDS: &[KindMap] = &[
    kind("const_item", "const"),
    kind("enum_item", "enum"),
    kind("function_item", "function"),
    kind("function_signature_item", "function_signature"),
    kind("impl_item", "impl"),
    kind("macro_definition", "macro"),
    kind("mod_item", "module"),
    kind("static_item", "static"),
    kind("struct_item", "struct"),
    kind("trait_item", "trait"),
    kind("type_item", "type"),
];

const PYTHON_KINDS: &[KindMap] = &[
    kind("class_definition", "class"),
    kind("function_definition", "function"),
];

const JS_KINDS: &[KindMap] = &[
    kind("class_declaration", "class"),
    kind("function_declaration", "function"),
    kind("generator_function_declaration", "function"),
    kind("method_definition", "method"),
];

const TS_KINDS: &[KindMap] = &[
    kind("abstract_class_declaration", "class"),
    kind("class_declaration", "class"),
    kind("enum_declaration", "enum"),
    kind("function_declaration", "function"),
    kind("generator_function_declaration", "function"),
    kind("interface_declaration", "interface"),
    kind("internal_module", "module"),
    kind("method_definition", "method"),
    kind("type_alias_declaration", "type"),
];

#[cfg(feature = "extra-languages")]
const CSHARP_KINDS: &[KindMap] = &[
    kind("class_declaration", "class"),
    kind("constructor_declaration", "constructor"),
    kind("delegate_declaration", "delegate"),
    kind("enum_declaration", "enum"),
    kind("interface_declaration", "interface"),
    kind("method_declaration", "method"),
    kind("namespace_declaration", "namespace"),
    kind("property_declaration", "property"),
    kind("record_declaration", "record"),
    kind("struct_declaration", "struct"),
];

const GO_KINDS: &[KindMap] = &[
    kind("function_declaration", "function"),
    kind("method_declaration", "method"),
    kind("type_declaration", "type"),
];

#[cfg(feature = "extra-languages")]
const ZIG_KINDS: &[KindMap] = &[
    kind("enum_declaration", "enum"),
    kind("function_declaration", "function"),
    kind("struct_declaration", "struct"),
    kind("variable_declaration", "variable"),
];

const CSS_KINDS: &[KindMap] = &[
    kind("import_statement", "import"),
    kind("keyframes_statement", "keyframes"),
    kind("rule_set", "selector"),
];

const HTML_KINDS: &[KindMap] = &[kind("element", "element"), kind("script_element", "script")];

const BASH_KINDS: &[KindMap] = &[kind("function_definition", "function")];

#[cfg(feature = "extra-languages")]
const SQL_KINDS: &[KindMap] = &[
    kind("create_database", "database"),
    kind("create_extension", "extension"),
    kind("create_function", "function"),
    kind("create_index", "index"),
    kind("create_materialized_view", "view"),
    kind("create_schema", "schema"),
    kind("create_sequence", "sequence"),
    kind("create_table", "table"),
    kind("create_trigger", "trigger"),
    kind("create_type", "type"),
    kind("create_view", "view"),
    kind("function_declaration", "function"),
];

const JAVA_KINDS: &[KindMap] = &[
    kind("annotation_type_declaration", "annotation"),
    kind("class_declaration", "class"),
    kind("constructor_declaration", "constructor"),
    kind("enum_declaration", "enum"),
    kind("interface_declaration", "interface"),
    kind("method_declaration", "method"),
    kind("record_declaration", "record"),
];

const C_KINDS: &[KindMap] = &[
    kind("enum_specifier", "enum"),
    kind("function_definition", "function"),
    kind("struct_specifier", "struct"),
    kind("union_specifier", "union"),
];

const CPP_KINDS: &[KindMap] = &[
    kind("class_specifier", "class"),
    kind("enum_specifier", "enum"),
    kind("function_definition", "function"),
    kind("namespace_definition", "namespace"),
    kind("struct_specifier", "struct"),
    kind("union_specifier", "union"),
];

#[cfg(feature = "extra-languages")]
const PHP_KINDS: &[KindMap] = &[
    kind("class_declaration", "class"),
    kind("enum_declaration", "enum"),
    kind("function_definition", "function"),
    kind("interface_declaration", "interface"),
    kind("method_declaration", "method"),
    kind("namespace_definition", "namespace"),
    kind("trait_declaration", "trait"),
];

#[cfg(feature = "extra-languages")]
const RUBY_KINDS: &[KindMap] = &[
    kind("class", "class"),
    kind("method", "method"),
    kind("module", "module"),
    kind("singleton_method", "method"),
];

#[cfg(feature = "extra-languages")]
const KOTLIN_KINDS: &[KindMap] = &[
    kind("class_declaration", "class"),
    kind("function_declaration", "function"),
    kind("object_declaration", "object"),
    kind("property_declaration", "property"),
];

#[cfg(feature = "extra-languages")]
const SCALA_KINDS: &[KindMap] = &[
    kind("class_definition", "class"),
    kind("function_definition", "function"),
    kind("object_definition", "object"),
    kind("trait_definition", "trait"),
    kind("type_definition", "type"),
    kind("val_definition", "val"),
];

static CORE_LANGUAGES: &[LanguageSpec] = &[
    LanguageSpec {
        name: "rust",
        aliases: &["rs"],
        extensions: &["rs"],
        filenames: &[],
        grammar: rust_language,
        symbol_kinds: RUST_KINDS,
        parent_kinds: &["impl_item", "mod_item", "trait_item"],
    },
    LanguageSpec {
        name: "python",
        aliases: &["py"],
        extensions: &["py", "pyi"],
        filenames: &[],
        grammar: python_language,
        symbol_kinds: PYTHON_KINDS,
        parent_kinds: &["class_definition"],
    },
    LanguageSpec {
        name: "typescript",
        aliases: &["ts"],
        extensions: &["ts", "mts", "cts"],
        filenames: &[],
        grammar: typescript_language,
        symbol_kinds: TS_KINDS,
        parent_kinds: &[
            "abstract_class_declaration",
            "class_declaration",
            "interface_declaration",
            "internal_module",
        ],
    },
    LanguageSpec {
        name: "tsx",
        aliases: &[],
        extensions: &["tsx"],
        filenames: &[],
        grammar: tsx_language,
        symbol_kinds: TS_KINDS,
        parent_kinds: &[
            "abstract_class_declaration",
            "class_declaration",
            "interface_declaration",
            "internal_module",
        ],
    },
    LanguageSpec {
        name: "javascript",
        aliases: &["js", "jsx"],
        extensions: &["js", "jsx", "mjs", "cjs"],
        filenames: &[],
        grammar: javascript_language,
        symbol_kinds: JS_KINDS,
        parent_kinds: &["class_declaration"],
    },
    LanguageSpec {
        name: "go",
        aliases: &["golang"],
        extensions: &["go"],
        filenames: &[],
        grammar: go_language,
        symbol_kinds: GO_KINDS,
        parent_kinds: &[],
    },
    LanguageSpec {
        name: "css",
        aliases: &[],
        extensions: &["css"],
        filenames: &[],
        grammar: css_language,
        symbol_kinds: CSS_KINDS,
        parent_kinds: &[],
    },
    LanguageSpec {
        name: "html",
        aliases: &["htm"],
        extensions: &["html", "htm"],
        filenames: &[],
        grammar: html_language,
        symbol_kinds: HTML_KINDS,
        parent_kinds: &["element"],
    },
    LanguageSpec {
        name: "bash",
        aliases: &["sh", "shell"],
        extensions: &["bash", "sh", "zsh"],
        filenames: &[".bashrc", ".bash_profile", ".zshrc", "bashrc", "zshrc"],
        grammar: bash_language,
        symbol_kinds: BASH_KINDS,
        parent_kinds: &[],
    },
    LanguageSpec {
        name: "java",
        aliases: &[],
        extensions: &["java"],
        filenames: &[],
        grammar: java_language,
        symbol_kinds: JAVA_KINDS,
        parent_kinds: &[
            "class_declaration",
            "enum_declaration",
            "interface_declaration",
            "record_declaration",
        ],
    },
    LanguageSpec {
        name: "c",
        aliases: &[],
        extensions: &["c", "h"],
        filenames: &[],
        grammar: c_language,
        symbol_kinds: C_KINDS,
        parent_kinds: &[],
    },
    LanguageSpec {
        name: "cpp",
        aliases: &["c++", "cc", "cxx", "hpp"],
        extensions: &["cpp", "cc", "cxx", "hpp", "hh", "hxx"],
        filenames: &[],
        grammar: cpp_language,
        symbol_kinds: CPP_KINDS,
        parent_kinds: &[
            "class_specifier",
            "namespace_definition",
            "struct_specifier",
        ],
    },
];

/// Grammars for less common languages, behind `extra-languages` (on by default).
/// Hosted servers leave it off: SQL, C#, Scala and Kotlin alone carry ~30 MB of
/// parse tables.
#[cfg(feature = "extra-languages")]
static EXTRA_LANGUAGES: &[LanguageSpec] = &[
    LanguageSpec {
        name: "csharp",
        aliases: &["c#", "cs"],
        extensions: &["cs"],
        filenames: &[],
        grammar: csharp_language,
        symbol_kinds: CSHARP_KINDS,
        parent_kinds: &[
            "class_declaration",
            "interface_declaration",
            "namespace_declaration",
            "record_declaration",
            "struct_declaration",
        ],
    },
    LanguageSpec {
        name: "zig",
        aliases: &["zed"],
        extensions: &["zig", "zon"],
        filenames: &[],
        grammar: zig_language,
        symbol_kinds: ZIG_KINDS,
        parent_kinds: &["struct_declaration", "enum_declaration"],
    },
    LanguageSpec {
        name: "sql",
        aliases: &[],
        extensions: &["sql"],
        filenames: &[],
        grammar: sql_language,
        symbol_kinds: SQL_KINDS,
        parent_kinds: &[],
    },
    LanguageSpec {
        name: "php",
        aliases: &[],
        extensions: &["php"],
        filenames: &[],
        grammar: php_language,
        symbol_kinds: PHP_KINDS,
        parent_kinds: &[
            "class_declaration",
            "enum_declaration",
            "interface_declaration",
            "trait_declaration",
        ],
    },
    LanguageSpec {
        name: "ruby",
        aliases: &["rb"],
        extensions: &["rb"],
        filenames: &["Rakefile", "Gemfile"],
        grammar: ruby_language,
        symbol_kinds: RUBY_KINDS,
        parent_kinds: &["class", "module"],
    },
    LanguageSpec {
        name: "kotlin",
        aliases: &["kt"],
        extensions: &["kt", "kts"],
        filenames: &[],
        grammar: kotlin_language,
        symbol_kinds: KOTLIN_KINDS,
        parent_kinds: &["class_declaration", "object_declaration"],
    },
    LanguageSpec {
        name: "scala",
        aliases: &["sc"],
        extensions: &["scala", "sc"],
        filenames: &[],
        grammar: scala_language,
        symbol_kinds: SCALA_KINDS,
        parent_kinds: &["class_definition", "object_definition", "trait_definition"],
    },
];
#[cfg(not(feature = "extra-languages"))]
static EXTRA_LANGUAGES: &[LanguageSpec] = &[];

pub(super) type Languages = std::iter::Chain<
    std::slice::Iter<'static, LanguageSpec>,
    std::slice::Iter<'static, LanguageSpec>,
>;

/// Every language this build supports.
pub(super) fn languages() -> Languages {
    CORE_LANGUAGES.iter().chain(EXTRA_LANGUAGES)
}
