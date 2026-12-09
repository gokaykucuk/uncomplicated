//! Sonar's Rust rules are Clippy lints: the lint each rule key stands for, the lint group it
//! belongs to (for `#[allow(clippy::<group>)]`), and the message Sonar reports Clippy's findings
//! with. Generated from sonar-rust's `clippy/rules.json` and `clippy-driver -W help`.

/// One Sonar rule backed by a Clippy lint.
#[derive(Debug, Clone, Copy)]
pub struct Lint {
    pub key: &'static str,
    /// Lint name without the `clippy::` prefix.
    pub lint: &'static str,
    /// Lint group: correctness, suspicious, style, complexity, perf, pedantic, restriction, nursery.
    pub group: &'static str,
    /// Message Sonar uses for issues imported from Clippy.
    pub message: &'static str,
}

pub static LINTS: &[Lint] = &[
    Lint {
        key: "S106",
        lint: "print_stdout",
        group: "restriction",
        message: "Use a logging framework to log this message to the console.",
    },
    Lint {
        key: "S107",
        lint: "too_many_arguments",
        group: "complexity",
        message: "Refactor the function to reduce the number of parameters.",
    },
    Lint {
        key: "S126",
        lint: "else_if_without_else",
        group: "restriction",
        message: "Add an `else` block to this `if`-`else if` chain.",
    },
    Lint {
        key: "S905",
        lint: "no_effect",
        group: "complexity",
        message: "Remove or correct this statement, as it has no effect.",
    },
    Lint {
        key: "S920",
        lint: "match_bool",
        group: "pedantic",
        message: "Replace this `match` expression with an `if-else` expression.",
    },
    Lint { key: "S1116", lint: "unnecessary_semicolon", group: "pedantic", message: "Remove this semicolon." },
    Lint {
        key: "S1488",
        lint: "let_and_return",
        group: "style",
        message: "Remove the `let` statement and return the expression directly.",
    },
    Lint {
        key: "S1612",
        lint: "redundant_closure_for_method_calls",
        group: "pedantic",
        message: "Replace this closure with a method reference.",
    },
    Lint {
        key: "S1656",
        lint: "self_assignment",
        group: "correctness",
        message: "Remove or correct this useless self-assignment.",
    },
    Lint {
        key: "S1751",
        lint: "never_loop",
        group: "correctness",
        message: "Refactor this loop to perform more than one iteration or remove it.",
    },
    Lint {
        key: "S1764",
        lint: "eq_op",
        group: "correctness",
        message: "Correct expressions where identical variables are used on both sides of a binary operator.",
    },
    Lint {
        key: "S1858",
        lint: "string_to_string",
        group: "restriction",
        message: "Remove the redundant `to_string()` call, or clone the string.",
    },
    Lint {
        key: "S1862",
        lint: "ifs_same_cond",
        group: "correctness",
        message: "Eliminate or alter consecutive `if` statements that share the same condition to prevent potential copy-paste errors.",
    },
    Lint {
        key: "S2148",
        lint: "unreadable_literal",
        group: "pedantic",
        message: "Use underscore delimiters to make the literal easier to read.",
    },
    Lint {
        key: "S2185",
        lint: "erasing_op",
        group: "correctness",
        message: "Replace `x * 0`, `0 / x`, or `x & 0` with a direct constant value.",
    },
    Lint {
        key: "S2193",
        lint: "while_float",
        group: "nursery",
        message: "Avoid using floating-point numbers as loop counters.",
    },
    Lint {
        key: "S2198",
        lint: "absurd_extreme_comparisons",
        group: "correctness",
        message: "Remove the unnecessary comparison or correct the logic to use an appropriate check.",
    },
    Lint {
        key: "S2208",
        lint: "wildcard_imports",
        group: "pedantic",
        message: "Replace this wildcard import with specific imports.",
    },
    Lint {
        key: "S2437",
        lint: "ineffective_bit_mask",
        group: "correctness",
        message: "Remove this unnecessary bit mask operation.",
    },
    Lint {
        key: "S2479",
        lint: "invisible_characters",
        group: "correctness",
        message: "Remove this invisible character from this literal.",
    },
    Lint {
        key: "S2589",
        lint: "overly_complex_bool_expr",
        group: "pedantic",
        message: "Simplify this boolean expression and eliminate unnecessary terminals.",
    },
    Lint {
        key: "S3498",
        lint: "redundant_field_names",
        group: "style",
        message: "Use the field init shorthand syntax.",
    },
    Lint {
        key: "S3723",
        lint: "possible_missing_comma",
        group: "correctness",
        message: "Ensure that array elements are separated by commas, especially when they contain binary operator expressions.",
    },
    Lint {
        key: "S3807",
        lint: "invalid_null_ptr_usage",
        group: "correctness",
        message: "Use `NonNull::dangling().as_ptr()` instead of `ptr::null()` to prevent undefined behavior.",
    },
    Lint {
        key: "S4275",
        lint: "misnamed_getters",
        group: "suspicious",
        message: "Access the expected field of the getter.",
    },
    Lint { key: "S4325", lint: "unnecessary_cast", group: "complexity", message: "Remove this unnecessary cast." },
    Lint {
        key: "S4962",
        lint: "zero_ptr",
        group: "style",
        message: "Use `ptr::null()` instead of `0 as` to cast to a null pointer.",
    },
    Lint {
        key: "S5856",
        lint: "invalid_regex",
        group: "correctness",
        message: "Correct the regex pattern to ensure it compiles without errors.",
    },
    Lint {
        key: "S6164",
        lint: "approx_constant",
        group: "correctness",
        message: "Replace approximate floating-point literals with their corresponding predefined constants from the standard library.",
    },
    Lint {
        key: "S6466",
        lint: "out_of_bounds_indexing",
        group: "correctness",
        message: "Accessing an array with an out-of-bounds index will cause a runtime panic.",
    },
    Lint {
        key: "S6913",
        lint: "min_max",
        group: "correctness",
        message: "Correct the order of min and max functions to avoid unintended constant results.",
    },
    Lint {
        key: "S7089",
        lint: "vec_init_then_push",
        group: "perf",
        message: "Use a vector literal to initialize the vector.",
    },
    Lint {
        key: "S7200",
        lint: "vec_resize_to_zero",
        group: "correctness",
        message: "Replace `Vec::resize(0, value)` with `Vec::clear()`, or swap the `Vec::resize` arguments.",
    },
    Lint {
        key: "S7411",
        lint: "branches_sharing_code",
        group: "nursery",
        message: "Refactor the code to avoid duplicating logic in multiple branches.",
    },
    Lint {
        key: "S7412",
        lint: "zst_offset",
        group: "correctness",
        message: "Remove the use of `offset` or `wrapping_add`/`wrapping_sub` on pointers to zero-sized types.",
    },
    Lint {
        key: "S7413",
        lint: "async_yields_async",
        group: "correctness",
        message: "Add `.await` to the returned future within the async context.",
    },
    Lint {
        key: "S7414",
        lint: "wrong_transmute",
        group: "correctness",
        message: "Remove or correct this transmute operation.",
    },
    Lint {
        key: "S7415",
        lint: "while_immutable_condition",
        group: "correctness",
        message: "Ensure that variables within the while condition are mutated in the body of the loop.",
    },
    Lint {
        key: "S7417",
        lint: "derive_ord_xor_partial_ord",
        group: "correctness",
        message: "Replace manual `PartialOrd` and `Ord` implementations with either entirely derived or entirely manual implementations.",
    },
    Lint {
        key: "S7418",
        lint: "useless_attribute",
        group: "correctness",
        message: "Remove this useless lint attribute, or place it on the imported items themselves.",
    },
    Lint {
        key: "S7419",
        lint: "unused_io_amount",
        group: "correctness",
        message: "Process the entire buffer with `write_all(&buffer)` or `read_exact(&buffer)`.",
    },
    Lint {
        key: "S7420",
        lint: "unsound_collection_transmute",
        group: "correctness",
        message: "Do not transmute collections of different types; use iteration and mapping instead.",
    },
    Lint {
        key: "S7421",
        lint: "unit_return_expecting_ord",
        group: "correctness",
        message: "Ensure the closure properly returns an `Ord` type or remove any extraneous semi-colons.",
    },
    Lint {
        key: "S7422",
        lint: "unit_hash",
        group: "correctness",
        message: "Replace `().hash(_)` with `0_u8.hash(_)` to yield a meaningful hash value.",
    },
    Lint {
        key: "S7423",
        lint: "unit_cmp",
        group: "correctness",
        message: "Remove comparisons and asserts involving the unit type `()`.",
    },
    Lint {
        key: "S7424",
        lint: "derived_hash_with_manual_eq",
        group: "correctness",
        message: "Replace this manually implemented `PartialEq` with the derived implementation.",
    },
    Lint {
        key: "S7425",
        lint: "uninit_assumed_init",
        group: "correctness",
        message: "Prevent undefined behavior by not using `MaybeUninit::uninit().assume_init()`.",
    },
    Lint {
        key: "S7426",
        lint: "enum_clike_unportable_variant",
        group: "correctness",
        message: "Replace this `repr(isize/usize)` with a portable type.",
    },
    Lint {
        key: "S7427",
        lint: "transmuting_null",
        group: "correctness",
        message: "Use `Option` to represent a nullable reference",
    },
    Lint {
        key: "S7428",
        lint: "match_str_case_mismatch",
        group: "correctness",
        message: "Refactor this `match` so that all arms compare strings in consistent casing.",
    },
    Lint {
        key: "S7429",
        lint: "transmute_null_to_fn",
        group: "correctness",
        message: "Use `Option<fn()>` to safely represent a nullable function pointer.",
    },
    Lint {
        key: "S7430",
        lint: "suspicious_splitn",
        group: "correctness",
        message: "Use `splitn` with at least two splits.",
    },
    Lint {
        key: "S7431",
        lint: "size_of_in_element_count",
        group: "correctness",
        message: "Use the element count directly instead of `size_of::<T>`.",
    },
    Lint {
        key: "S7432",
        lint: "reversed_empty_ranges",
        group: "correctness",
        message: "Invert the start and end values of the range, and reverse it with `.rev()`.",
    },
    Lint {
        key: "S7433",
        lint: "cast_slice_different_sizes",
        group: "correctness",
        message: "Replace this potentially incorrect cast with a safe alternative.",
    },
    Lint {
        key: "S7436",
        lint: "redundant_comparisons",
        group: "correctness",
        message: "Remove this redundant comparison, or correct the intended comparison logic.",
    },
    Lint {
        key: "S7437",
        lint: "almost_swapped",
        group: "correctness",
        message: "Use `std::mem::swap(&mut var1, &mut var2)` instead of `var1 = var2; var2 = var1;`.",
    },
    Lint {
        key: "S7438",
        lint: "bad_bit_mask",
        group: "correctness",
        message: "Correct this bit mask to ensure the comparison does not always yield the same result.",
    },
    Lint {
        key: "S7439",
        lint: "impossible_comparisons",
        group: "correctness",
        message: "Refactor or remove this comparison that always evaluates to false.",
    },
    Lint {
        key: "S7440",
        lint: "recursive_format_impl",
        group: "correctness",
        message: "Refactor this formatting implementation to avoid infinite recursion.",
    },
    Lint {
        key: "S7441",
        lint: "read_line_without_trim",
        group: "correctness",
        message: "Always trim the trailing newline when using `Stdin::read_line`.",
    },
    Lint {
        key: "S7442",
        lint: "panicking_unwrap",
        group: "correctness",
        message: "Avoid using `unwrap()` in conditions that will always cause a panic. Use explicit `panic!()` if panicking is intended.",
    },
    Lint {
        key: "S7443",
        lint: "eager_transmute",
        group: "correctness",
        message: "Make sure that this call to `std::mem::transmute` is lazily evaluated.",
    },
    Lint {
        key: "S7444",
        lint: "panicking_overflow_checks",
        group: "correctness",
        message: "Use safe methods like `checked_add` or `overflowing_add` instead of C-style overflow checks.",
    },
    Lint {
        key: "S7445",
        lint: "option_env_unwrap",
        group: "correctness",
        message: "Use `env!(...)` to ensure compile-time checking of the environment variable.",
    },
    Lint {
        key: "S7446",
        lint: "not_unsafe_ptr_arg_deref",
        group: "correctness",
        message: "Mark this function as `unsafe` to indicate that it dereferences raw pointer arguments.",
    },
    Lint {
        key: "S7447",
        lint: "nonsensical_open_options",
        group: "correctness",
        message: "Ensure that these file open options are consistent and do not conflict with each other.",
    },
    Lint {
        key: "S7448",
        lint: "non_octal_unix_permissions",
        group: "correctness",
        message: "Use octal values to set Unix file permissions.",
    },
    Lint {
        key: "S7449",
        lint: "inline_fn_without_body",
        group: "correctness",
        message: "Remove the `#[inline]` attribute from this trait method; it has no effect.",
    },
    Lint {
        key: "S7450",
        lint: "let_underscore_lock",
        group: "correctness",
        message: "Refactor this code to not drop the lock guard immediately after acquiring it.",
    },
    Lint {
        key: "S7451",
        lint: "modulo_one",
        group: "correctness",
        message: "Refactor the code to remove the `% 1` or `% -1` operation.",
    },
    Lint { key: "S7453", lint: "mut_from_ref", group: "correctness", message: "Declare this parameter as mutable." },
    Lint {
        key: "S7454",
        lint: "mistyped_literal_suffixes",
        group: "correctness",
        message: "Use the correct suffix for this literal to represent the intended value.",
    },
    Lint {
        key: "S7455",
        lint: "iter_next_loop",
        group: "correctness",
        message: "Remove or replace the loop over the result of this `next()` call.",
    },
    Lint {
        key: "S7456",
        lint: "iter_skip_zero",
        group: "correctness",
        message: "Remove `.skip(0)` from the iterator or change it to `.skip(1)` if the intention is to skip the first element.",
    },
    Lint {
        key: "S7457",
        lint: "iterator_step_by_zero",
        group: "correctness",
        message: "Correct the step value in this `.step_by(0)` call.",
    },
    Lint {
        key: "S7458",
        lint: "inherent_to_string_shadow_display",
        group: "correctness",
        message: "Remove this `to_string` function as it will shadow the `Display` trait implementation.",
    },
    Lint { key: "S7459", lint: "uninit_vec", group: "correctness", message: "Initialize this vector before using it." },
    Lint {
        key: "S7460",
        lint: "serde_api_misuse",
        group: "correctness",
        message: "Implement the `write_str` function as well.",
    },
    Lint {
        key: "S7461",
        lint: "impl_hash_borrow_with_str_and_bytes",
        group: "correctness",
        message: "Remove one of the incompatible `Hash`, `Borrow<str>` or `Borrow<[u8]>` implementations.",
    },
    Lint {
        key: "S7462",
        lint: "mem_replace_with_uninit",
        group: "correctness",
        message: "Replace this value with a safer alternative to avoid undefined behavior.",
    },
    Lint {
        key: "S7463",
        lint: "inverted_saturating_sub",
        group: "correctness",
        message: "Substitute this conditional subtraction with `saturating_sub`.",
    },
    Lint {
        key: "S7464",
        lint: "infinite_iter",
        group: "correctness",
        message: "Apply a terminating operation to this infinite iterator.",
    },
];

/// Former names of lints Clippy renamed, as they may still appear in reports and attributes.
pub static RENAMED: &[(&str, &str)] =
    &[("misnamed_getter", "misnamed_getters"), ("invalid_null_ptr_usage", "invalid_null_arguments")];

/// The lint a rule key stands for.
pub fn by_key(key: &str) -> Option<&'static Lint> {
    LINTS.iter().find(|l| l.key == key)
}

/// Sonar's message for a rule backed by a Clippy lint (empty for other keys).
pub fn message(key: &str) -> &'static str {
    by_key(key).map_or("", |l| l.message)
}

/// The rule a Clippy lint name (with or without `clippy::`, current or former name) maps to.
pub fn by_lint(name: &str) -> Option<&'static Lint> {
    let name = name.strip_prefix("clippy::").unwrap_or(name);
    LINTS.iter().find(|l| l.lint == name).or_else(|| {
        let other = RENAMED.iter().find_map(|&(old, new)| {
            if old == name {
                Some(new)
            } else if new == name {
                Some(old)
            } else {
                None
            }
        })?;
        LINTS.iter().find(|l| l.lint == other)
    })
}

/// Whether `#[allow(clippy::<name>)]` silences the lint of `key`: the lint itself, its group, or
/// `clippy::all` (every group but pedantic, restriction, nursery and cargo).
pub fn allowed_by(key: &str, name: &str) -> bool {
    let Some(l) = by_key(key) else { return false };
    let name = name.strip_prefix("clippy::").unwrap_or(name);
    name == l.lint
        || name == l.group
        || RENAMED.iter().any(|(old, new)| (*old == l.lint && *new == name) || (*new == l.lint && *old == name))
        || (name == "all" && matches!(l.group, "correctness" | "suspicious" | "style" | "complexity" | "perf"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_catalog_rule_has_a_lint() {
        for m in uc_core::Catalog::get().rust() {
            if m.key.starts_with('S') && !matches!(m.key.as_str(), "S2260" | "S3776") {
                assert!(by_key(&m.key).is_some(), "{} has no Clippy lint", m.key);
            }
        }
        assert_eq!(by_lint("clippy::eq_op").map(|l| l.key), Some("S1764"));
        assert_eq!(by_lint("misnamed_getters").map(|l| l.key), Some("S4275"));
        assert!(allowed_by("S1764", "all"));
        assert!(allowed_by("S1764", "correctness"));
        assert!(!allowed_by("S2148", "all"));
        assert!(allowed_by("S2148", "pedantic"));
    }
}
