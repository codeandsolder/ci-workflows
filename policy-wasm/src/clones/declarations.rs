//! Prove declaration-only clone spans using parsed Rust field lists.
//!
//! The clone scanner reports line ranges rather than token spans. Require
//! whole lines inside the field-list delimiters and exclude every line
//! containing an expression, attribute, macro, or unparsed type. In
//! particular, const-generic computations are not declaration-only.
use proc_macro2::{Span, extra::DelimSpan};
use syn::{spanned::Spanned, visit::Visit};

type Range = (usize, usize);

#[derive(Default)]
struct Excluded {
    ranges: Vec<Range>,
    unknown: bool,
}

impl Excluded {
    fn exclude(&mut self, span: Span) {
        let start = span.start().line;
        let end = span.end().line;
        if start == 0 || end < start {
            self.unknown = true;
        } else {
            self.ranges.push((start, end));
        }
    }
}

impl<'ast> Visit<'ast> for Excluded {
    fn visit_expr(&mut self, expr: &'ast syn::Expr) {
        self.exclude(expr.span());
    }

    fn visit_attribute(&mut self, attribute: &'ast syn::Attribute) {
        self.exclude(attribute.span());
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        self.exclude(mac.span());
    }

    fn visit_type(&mut self, ty: &'ast syn::Type) {
        if matches!(ty, syn::Type::Verbatim(_)) {
            self.unknown = true;
        } else {
            syn::visit::visit_type(self, ty);
        }
    }
}

#[derive(Default)]
struct Declarations {
    ranges: Vec<Range>,
}

impl Declarations {
    fn fields<'ast>(
        &mut self,
        delimiters: DelimSpan,
        fields: impl Iterator<Item = &'ast syn::Field>,
    ) {
        let opening = delimiters.open().end().line;
        let closing = delimiters.close().start().line;
        if opening == 0 || closing <= opening + 1 {
            return;
        }
        let mut excluded = Excluded::default();
        for field in fields {
            excluded.visit_field(field);
        }
        if excluded.unknown {
            return;
        }
        excluded.ranges.sort_unstable();
        let mut start = opening + 1;
        let end = closing - 1;
        for (first, last) in excluded.ranges {
            if last < start {
                continue;
            }
            if first > end {
                break;
            }
            if start < first {
                self.ranges.push((start, first - 1));
            }
            start = last.saturating_add(1).max(start);
            if start > end {
                return;
            }
        }
        self.ranges.push((start, end));
    }
}

impl<'ast> Visit<'ast> for Declarations {
    fn visit_fields_named(&mut self, fields: &'ast syn::FieldsNamed) {
        self.fields(fields.brace_token.span, fields.named.iter());
    }

    fn visit_fields_unnamed(&mut self, fields: &'ast syn::FieldsUnnamed) {
        self.fields(fields.paren_token.span, fields.unnamed.iter());
    }
}

pub(super) fn ranges(source: &str) -> Vec<Range> {
    let Ok(file) = syn::parse_file(source) else {
        return Vec::new();
    };
    let mut declarations = Declarations::default();
    declarations.visit_file(&file);
    declarations.ranges.sort_unstable();
    declarations.ranges
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_tests::contains;

    #[test]
    fn only_complete_field_list_interior_lines_are_declarations() {
        let source = concat!(
            "struct A<T> {\n",
            "    pub(super) alpha: T,\n",
            "    pub(super) beta: T,\n",
            "    bytes: [u8; {\n",
            "        let n = 8; n * 2\n",
            "    }],\n",
            "    #[cfg(feature = \"x\")]\n",
            "    choice: Option<T>,\n",
            "    generated: ty!(),\n",
            "    tail: T,\n",
            "}\n",
            "fn production() {\n",
            "    let _ = A { alpha: 0, beta: 1, bytes: [], tail: 0 };\n",
            "}\n",
            "enum E { Named {\n",
            "    one: u8,\n",
            "    two: u8,\n",
            "}, Tuple(\n",
            "    u8,\n",
            "    u8,\n",
            "), Unit }\n",
            "union U {\n",
            "    word: u32,\n",
            "    byte: u8,\n",
            "}\n",
        );
        let ranges = ranges(source);
        for (start, end) in [(2, 3), (8, 8), (10, 10), (16, 17), (19, 20), (23, 24)] {
            assert!(contains(&ranges, start, end), "{start}..{end}: {ranges:?}");
        }
        for (start, end) in [
            (1, 3),
            (3, 5),
            (4, 6),
            (7, 7),
            (9, 9),
            (10, 11),
            (12, 14),
            (16, 19),
        ] {
            assert!(!contains(&ranges, start, end), "{start}..{end}: {ranges:?}");
        }
    }

    #[test]
    fn opaque_macros_invalid_files_and_struct_literals_never_prove_fields() {
        for source in [
            "macro_rules! fake { () => { struct S {\n a: T,\n b: T,\n } }; }",
            "fn f() { let x = S {\n a: f(),\n b: f(),\n }; }",
            "struct Broken {\n a: T,\n b: T,\n",
        ] {
            assert!(ranges(source).is_empty(), "{source}");
        }
    }
}
