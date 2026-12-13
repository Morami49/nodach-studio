"""BQ-session-sync A (G-test-names): the Studio runner accepts scenarios named after their BQ item.

Reads the three helpers out of studio/tests/scenarios.py without importing it (importing would need Playwright and
write the wrapped page), so this runs with plain Python like the other script tests.
"""
import ast
from pathlib import Path

SRC = Path(__file__).resolve().parent.parent / "studio" / "tests" / "scenarios.py"
_tree = ast.parse(SRC.read_text())
_ns: dict = {}
exec(compile(ast.Module([n for n in _tree.body if isinstance(n, ast.FunctionDef) and n.name in ("scenario_id", "selected", "check_names")],
                        type_ignores=[]), str(SRC), "exec"), _ns)
scenario_id, selected, check_names = _ns["scenario_id"], _ns["selected"], _ns["check_names"]


def _sc(name):
    f = lambda b: None
    f.__name__ = name
    return f


def test_ids_old_and_new():
    assert scenario_id("s58_classic_tabs") == "s58"
    assert scenario_id("s_k1_map_code_node") == "s_k1_map_code_node"


def test_studio_only_matches_numbers_exactly_and_names_by_prefix():
    assert selected("s58_classic_tabs", None) and selected("s58_classic_tabs", "")
    assert selected("s58_classic_tabs", "s57,s58")
    assert not selected("s108_k1_code_node", "s10")
    assert selected("s_k1_map_code_node", "s_k1_map_code_node")
    assert selected("s_k1_map_code_node", "s_k1"), "a BQ prefix runs all of that item's scenarios"
    assert selected("s_k1_map_code_node", "s58, s_k1_map")
    assert not selected("s_k1_map_code_node", "s_k")
    assert not selected("s_k10_other", "s_k1")
    assert not selected("s58_classic_tabs", "s"), "a bare 's' never runs everything"


def test_names_that_clash_or_dont_follow_the_rule_are_caught():
    assert check_names([_sc("s58_a"), _sc("s_k1_map"), _sc("s_k1_map_more")]) == []
    bad = check_names([_sc("s106_old_words"), _sc("s106_k1_code_node")])
    assert len(bad) == 1 and "s106 is taken by s106_old_words" in bad[0], bad
    assert len(check_names([_sc("k1_map")])) == 1
    assert len(check_names([_sc("s_k1_map"), _sc("s_k1_map")])) == 1


if __name__ == "__main__":
    for name, fn in list(globals().items()):
        if name.startswith("test_"):
            fn()
            print("ok", name)
