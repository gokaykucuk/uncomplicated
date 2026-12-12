//! Per-file facts that cross-file analyses need: the declarations and references of a Go file
//! (package-level checks) and the imports and exports of a JS/TS module (module-graph checks).
//! Summaries are computed during per-file analysis and cached with the file's result, so
//! cross-file passes never re-parse unchanged files.

use serde::{Deserialize, Serialize};

use crate::issue::Location;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Summary {
    Go(GoSummary),
    Js(JsSummary),
    Rust(RustSummary),
}

impl Summary {
    pub fn go(&self) -> Option<&GoSummary> {
        match self {
            Self::Go(g) => Some(g),
            _ => None,
        }
    }

    pub fn js(&self) -> Option<&JsSummary> {
        match self {
            Self::Js(j) => Some(j),
            _ => None,
        }
    }

    pub fn rust(&self) -> Option<&RustSummary> {
        match self {
            Self::Rust(r) => Some(r),
            _ => None,
        }
    }
}

/// A trait named in a `#[derive(...)]` attribute of a type.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RustDerive {
    /// Last path segment (`Ord` for `std::cmp::Ord`).
    pub name: String,
    /// Location of the trait name inside the attribute.
    pub loc: Location,
}

/// A struct, enum or union declared in a Rust file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RustTypeDecl {
    pub name: String,
    pub derives: Vec<RustDerive>,
}

/// A trait implementation (`impl Trait for Type`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RustImpl {
    /// Last path segment of the trait (`PartialOrd`, `Borrow`).
    pub trait_name: String,
    /// Generic arguments of the trait, whitespace removed (`<str>` for `Borrow<str>`), or empty.
    pub trait_args: String,
    /// Last path segment of the implementing type, without generics or references.
    pub self_type: String,
    /// Location of the `impl` keyword.
    pub loc: Location,
}

/// An inherent method (`impl Type { fn name(...) }`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RustMethod {
    pub self_type: String,
    pub name: String,
    /// `fn to_string(&self) -> String`: no generics, only `&self`, returns `String`.
    pub to_string_like: bool,
    /// Location of the method name.
    pub loc: Location,
}

/// Lines covered by an `#[allow(clippy::lint)]` / `#[expect(...)]` attribute (`lint` may be a
/// lint group such as `correctness`, or `all`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RustAllow {
    pub start_line: u32,
    pub end_line: u32,
    pub lint: String,
}

/// An out-of-line module declared in a Rust file (`mod name;`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RustModDecl {
    /// Where its file may be, relative to the analysis root (`a/b.rs`, `a/b/mod.rs`, or the
    /// `#[path]`).
    pub paths: Vec<String>,
    /// Declared in test code (`#[cfg(test)] mod tests;`, or inside a test module).
    pub test: bool,
}

/// Crate-level facts of a Rust file: which types derive which traits, which traits are
/// implemented by hand, and the file's suppressions. A derive and the manual impl it conflicts
/// with may live in different files of the crate.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RustSummary {
    pub types: Vec<RustTypeDecl>,
    pub impls: Vec<RustImpl>,
    pub methods: Vec<RustMethod>,
    /// Lines with a `NOSONAR` comment.
    pub nosonar: Vec<u32>,
    pub allows: Vec<RustAllow>,
    /// Lines of `#[cfg(test)]` modules and `#[test]` functions, as (start, end) line pairs.
    pub test_lines: Vec<(u32, u32)>,
    /// Clippy lints allowed by the file's top-level `#![allow(...)]` / `#![expect(...)]`: for a
    /// crate root (`lib.rs`, `main.rs`), the whole crate.
    #[serde(default)]
    pub file_allows: Vec<String>,
    #[serde(default)]
    pub mods: Vec<RustModDecl>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GoDeclKind {
    Func,
    Type,
    Var,
    Const,
}

/// A package-level declaration (functions, not methods).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoDecl {
    pub name: String,
    pub kind: GoDeclKind,
    /// Location of the declared name.
    pub loc: Location,
    /// Functions: the last result is `error`.
    pub returns_error: bool,
    /// Functions declared without a body (implemented in assembly or linked in).
    pub no_body: bool,
    /// Constants: 1-based index of the `const (...)` group in the file (0 for a single spec),
    /// so a group whose constants are used together (iota enums) is used as a whole.
    pub group: u32,
    /// Types: the `sync`/`sync/atomic` type held directly by value (`sync.Mutex`), if any.
    pub lock: Option<String>,
    /// Types: `lock` is the type of a field of this struct (what the per-file UG1018 sees), not
    /// nested in an array or anonymous struct.
    pub lock_direct: bool,
    /// Types: name hashes of the package-local named types held by value (struct fields,
    /// embedded fields, array elements, the underlying type of `type A B`), so lock-containing
    /// types can be resolved across files.
    pub value_fields: Vec<u64>,
}

/// A call statement `f(...)` whose results are discarded, `f` a bare identifier that is not a
/// local of the file (so a package-level function or a dot import).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoCall {
    /// Name hash of the callee (xxh3 of the name, `uc_go::name_hash`).
    pub name: u64,
    /// Location of the call expression.
    pub loc: Location,
}

/// A discarded call of a standard-library function whose error must be checked (`os.Remove`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoStdCall {
    /// `os.Remove`, `json.Unmarshal` (import path's package name and function).
    pub func: String,
    pub loc: Location,
}

/// A value of a named type (maybe package-local) copied by a receiver or parameter.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoValueUse {
    /// Name hash of the type.
    pub type_name: u64,
    /// Location of the parameter name (or of its type when unnamed).
    pub loc: Location,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GoSummary {
    /// Package clause name (`foo`, `foo_test`, `main`).
    pub package: String,
    pub decls: Vec<GoDecl>,
    /// Name hashes of every identifier and type name used outside its own package-level
    /// declaration (sorted, deduplicated).
    pub refs: Vec<u64>,
    pub calls: Vec<GoCall>,
    pub std_calls: Vec<GoStdCall>,
    pub value_uses: Vec<GoValueUse>,
    /// The file uses `//go:linkname`, `//export` or cgo: unused-symbol checks are unreliable.
    pub opaque: bool,
    /// Name hashes of the remote symbols of `//go:linkname local remote` directives (another
    /// package may pull an unexported function of ours by name).
    pub linknames: Vec<u64>,
    /// Lines with a `NOSONAR` comment (sorted), for issues reported by cross-file passes.
    pub nosonar: Vec<u32>,
    /// `//nolint[:a,b]` comments (golangci-lint): line and linter list (empty for all linters).
    pub nolint: Vec<(u32, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JsImportKind {
    /// `import ... from "x"` / `import "x"` / `import x = require("x")`.
    Static,
    /// `export ... from "x"`.
    ReExport,
    /// `import("x")`.
    Dynamic,
    /// `require("x")`.
    Require,
}

/// One binding of an import or re-export statement.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsImportName {
    /// Name imported from the target module: an export name, `default`, or `*` (namespace
    /// import, `export * as ns`, or `export *`).
    pub name: String,
    /// Re-exports: the name this module exports it as (`None` for `export * from`).
    pub exported: Option<String>,
    /// `type` modifier on the binding or on the statement.
    pub type_only: bool,
    /// The binding is used as a value (always true in JS; TypeScript elides imports only used
    /// as types). Re-exported bindings count as used.
    pub value_used: bool,
    /// Location of the imported name.
    pub loc: Location,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsImport {
    pub specifier: String,
    pub kind: JsImportKind,
    /// Imported bindings; empty for side-effect imports, dynamic imports and requires.
    pub names: Vec<JsImportName>,
    /// `import type` / `export type` statement (erased at compile time: no runtime edge).
    pub type_only: bool,
    /// Dynamic imports and requires: inside a function (evaluated lazily).
    pub in_function: bool,
    /// Location of the specifier string.
    pub loc: Location,
    /// Cross-file rules suppressed at this statement (`NOSONAR`, `eslint-disable` comments,
    /// `@ts-expect-error` / `@ts-ignore` for resolution rules).
    pub suppressed: Vec<String>,
}

impl JsImport {
    /// True if the statement is kept at runtime: it isn't type-only, and in TypeScript at least
    /// one binding is used as a value (or it's a side-effect import or a re-export).
    pub fn is_runtime(&self) -> bool {
        !self.type_only
            && (self.names.is_empty() || self.names.iter().any(|n| !n.type_only && (n.value_used || n.exported.is_some())))
    }
}

/// A name exported by a module.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsExport {
    /// Exported name (`default` for default exports).
    pub name: String,
    /// The export is a type (interface, type alias, `export type`).
    pub type_only: bool,
    /// Re-exports: index into [`JsSummary::imports`] of the statement it comes from, with the
    /// name imported there (`*` for namespaces).
    pub source: Option<(u32, String)>,
    /// Location of the exported name.
    pub loc: Location,
    /// Cross-file rules suppressed at this export.
    pub suppressed: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct JsSummary {
    pub imports: Vec<JsImport>,
    /// Exported names, `default` included, types included. `export * from` statements are the
    /// re-export imports with a `*` name and no `exported` name.
    pub exports: Vec<JsExport>,
    /// Uses `module.exports` / `exports.x` / `define(...)` (CommonJS / AMD), or TypeScript's
    /// `export =`: the named exports can't be listed.
    pub commonjs: bool,
    /// Has ESM syntax (`import` / `export`).
    pub esm: bool,
    /// Specifiers of `declare module "x" { ... }` blocks (module augmentation: they add exports
    /// to another module).
    pub augments: Vec<String>,
}

impl JsSummary {
    /// `export * from "x"` statements, as indices into `imports`.
    pub fn star_exports(&self) -> impl Iterator<Item = usize> + '_ {
        self.imports.iter().enumerate().filter_map(|(i, im)| {
            (im.kind == JsImportKind::ReExport && im.names.iter().any(|n| n.name == "*" && n.exported.is_none()))
                .then_some(i)
        })
    }
}
