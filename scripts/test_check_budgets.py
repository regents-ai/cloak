#!/usr/bin/env python3
"""Unit tests for scripts/check_budgets.py."""

import unittest

import check_budgets


class CheckBudgetsTests(unittest.TestCase):
    def test_is_non_prod_excludes_dev_tests_formal_and_scripts(self) -> None:
        self.assertTrue(check_budgets.is_non_prod("app/Sources/RegentsCloak/Dev/UnslothBreakUI.swift"))
        self.assertTrue(check_budgets.is_non_prod("app/Tests/CloakTests/FooTests.swift"))
        self.assertTrue(check_budgets.is_non_prod("core/crates/cloak-core/tests/foo.rs"))
        self.assertTrue(check_budgets.is_non_prod("formal/models/Foo.tla"))
        self.assertTrue(check_budgets.is_non_prod("scripts/check_budgets.py"))
        self.assertTrue(check_budgets.is_non_prod("handoff/server_test.go"))
        self.assertFalse(check_budgets.is_non_prod("app/Sources/RegentsCloak/ShieldedWallet.swift"))
        self.assertFalse(check_budgets.is_non_prod("wallet/engine/src/hardware.rs"))

    def test_rust_cfg_test_counts_exact_test_blocks_and_preserves_debug_cfg(self) -> None:
        src = '''
pub fn prod_fn() -> &'static str {
    "#[cfg(test)] not an attribute"
}

#[cfg(any(test, debug_assertions))]
pub fn debug_helper() -> usize {
    1
}

#[cfg(not(test))]
pub fn non_test_only() -> usize {
    2
}

#[cfg(test)]
use std::collections::HashMap;

#[cfg(test)]
#[allow(dead_code)]
mod tests {
    use super::*;

    fn brace_traps<'a>(s: &'a str) -> &'static str {
        let _c = '}';
        let _s = "}}}";
        let _r = r#"
        } not end of mod
        "#;
        /* nested /* } */ comment */
        // } line comment
        s;
        "ok"
    }

    #[test]
    fn works() {
        assert_eq!(prod_fn().len() > 0, true);
    }
}
'''
        # Line 16 (`#[cfg(test)]`)..17 (`use ...;`) = 2 lines
        # Line 19 (`#[cfg(test)]`)..40 (`}`) = 22 lines
        self.assertEqual(check_budgets.count_rust_cfg_test_lines(src), 24)

    def test_split_legacy_and_desktop_gpui_budgets(self) -> None:
        self.assertEqual(
            check_budgets.MAX_PROD_LOC,
            check_budgets.MAX_LEGACY_PROD_LOC + check_budgets.MAX_DESKTOP_PROD_LOC,
        )
        self.assertEqual(check_budgets.MAX_DESKTOP_PROD_LOC, 295_000)
        self.assertTrue(check_budgets.is_desktop_prod("desktop/src/main.rs"))
        self.assertTrue(check_budgets.is_desktop_prod("desktop-gpui/crates/app/src/lib.rs"))
        self.assertTrue(check_budgets.is_desktop_prod("packs/peer-bridge/src/lib.rs"))
        self.assertFalse(check_budgets.is_desktop_prod("desktop/tests/smoke.rs"))
        self.assertFalse(check_budgets.is_desktop_prod("app/Sources/RegentsCloak/App.swift"))
        self.assertFalse(check_budgets.is_desktop_prod("windows/src/App.tsx"))


if __name__ == "__main__":
    unittest.main()
