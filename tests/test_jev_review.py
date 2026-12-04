import contextlib
import io
import json
import os
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
import jev_review as jr  # noqa: E402

ARTICLE = """---
title: "Test title"
subtitle: 'A subtitle'
---
Intro paragraph.

## One

First section text.

## Two

Second section text.
"""


def fake_response(questions, score=3.0, noul=0.5, tokens=1000, overrides=None):
    """Build a Jev-shaped response for whatever questions were sent."""
    answers = {}
    for k, q in questions.items():
        if q["type"] == "score":
            answers[k] = {"score": score, "confidence": 0.9}
        else:
            answers[k] = {"noul": 0.8 if k in ("promise", "ending") else noul}
    for k, v in (overrides or {}).items():
        answers[k] = v
    return {"model": "jev-latest", "answers": answers, "usage": {"input_tokens": tokens}}


def metric(mean, lo=None, hi=None, kind="score", label="X"):
    return {"label": label, "kind": kind, "mean": mean,
            "min": mean if lo is None else lo, "max": mean if hi is None else hi}


class Frontmatter(unittest.TestCase):
    def test_quotes_and_plain(self):
        meta, body = jr.parse_frontmatter('---\ntitle: "Hello: world"\nsubtitle: \'Sub\'\nslug: plain\n---\nBody')
        self.assertEqual(meta, {"title": "Hello: world", "subtitle": "Sub", "slug": "plain"})
        self.assertEqual(body, "Body")

    def test_inline_and_block_lists(self):
        meta, _ = jr.parse_frontmatter('---\ntags: [a, "b, c", \'d\']\neditions:\n  - full-stack\n  - "hardware"\n---\nx')
        self.assertEqual(meta["tags"], ["a", "b, c", "d"])
        self.assertEqual(meta["editions"], ["full-stack", "hardware"])

    def test_unparseable_lines_ignored(self):
        meta, _ = jr.parse_frontmatter("---\n# comment\nnot a pair\ntitle: ok\n  indented: nope\n---\nx")
        self.assertEqual(meta, {"title": "ok"})

    def test_no_frontmatter_or_unclosed(self):
        self.assertEqual(jr.parse_frontmatter("# Hi\ntext"), ({}, "# Hi\ntext"))
        self.assertEqual(jr.parse_frontmatter("---\ntitle: x\nno end")[0], {})

    def test_heading_fallback_and_overrides(self):
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "a.md")
            with open(p, "w", encoding="utf-8") as f:
                f.write("# My Heading\n\nIntro\n\n## Part\n\ntext\n")
            title, sub, body = jr.read_article(p)
            self.assertEqual((title, sub), ("My Heading", ""))
            self.assertNotIn("My Heading", body)
            self.assertIn("## Part", body)
            title, sub, _ = jr.read_article(p, title="Flag", subtitle="Sub")
            self.assertEqual((title, sub), ("Flag", "Sub"))

    def test_frontmatter_title_keeps_h1(self):
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "a.md")
            with open(p, "w", encoding="utf-8") as f:
                f.write("---\ntitle: FM\n---\n# Heading\ntext")
            title, _, body = jr.read_article(p)
            self.assertEqual(title, "FM")
            self.assertIn("# Heading", body)

    def test_heading_in_code_fence_not_title(self):
        title, body = jr.pull_heading("```\n# not a title\n```\n# Real\n")
        self.assertEqual(title, "Real")
        self.assertIn("# not a title", body)


class Sections(unittest.TestCase):
    def test_intro_and_sections(self):
        intro, secs = jr.split_sections("Intro\n\n## A\n\none\n\n### B\n\ntwo")
        self.assertEqual(intro, "Intro")
        self.assertEqual([s["heading"] for s in secs], ["A", "B"])
        self.assertEqual(secs[1]["text"], "two")

    def test_code_fence_hashes_ignored(self):
        _, secs = jr.split_sections("## A\n\n```sh\n# comment\n## also\n```\n\nafter")
        self.assertEqual(len(secs), 1)
        self.assertIn("# comment", secs[0]["text"])

    def test_more_than_twelve_sections(self):
        body = "\n".join(f"## H{i}\ntext{i}" for i in range(15))
        _, secs = jr.split_sections(body)
        self.assertEqual(len(secs), jr.MAX_SECTIONS)
        self.assertIn("## H14", secs[-1]["text"])


class Targets(unittest.TestCase):
    def result(self, **m):
        return {"metrics": {k: v for k, v in m.items()}}

    def test_at_least_and_max(self):
        r = self.result(a=metric(6.9, label="A"), b=metric(25, kind="check", label="B"), c=metric(45, kind="check", label="C"))
        misses = jr.check_targets(r, {"a": 7, "b": {"max": 30}, "c": {"max": 30}})
        self.assertEqual(len(misses), 2)
        self.assertIn("A: 6.9 (target >= 7)", misses[0])
        self.assertIn("C: 45 (target <= 30)", misses[1])

    def test_exact_boundary_passes(self):
        r = self.result(a=metric(7.0), b=metric(30, kind="check"))
        self.assertEqual(jr.check_targets(r, {"a": 7, "b": {"max": 30}}), [])

    def test_borderline(self):
        self.assertEqual(jr.judge(metric(6.7, 6.5, 7.2), 7), (False, True))
        self.assertEqual(jr.judge(metric(7.4, 7.2, 7.6), 7), (True, False))
        self.assertEqual(jr.judge(metric(7.0, 7.0, 7.0), 7), (True, False))  # one run: never borderline
        self.assertEqual(jr.judge(metric(28, 20, 35, kind="check"), {"max": 30}), (True, True))
        miss = jr.check_targets(self.result(a=metric(6.7, 6.5, 7.2, label="A")), {"a": 7})
        self.assertTrue(miss[0].endswith("(borderline)"))


class Aggregation(unittest.TestCase):
    def test_mean_min_max_across_runs(self):
        body = "Intro\n\n## One\n\ntext"
        state, q, secs, sids, hids = jr.build_questions("T", "S", body, [])
        scores = [2.0, 3.0, 4.0]
        runs = [jr.parse_run(fake_response(q, score=s, noul=n), q, jr.SCORES, jr.CHECKS, secs, sids, [], hids)
                for s, n in zip(scores, [0.2, 0.4, 0.6])]
        agg = jr.aggregate(runs)
        h = agg["metrics"]["headline"]
        self.assertEqual((h["min"], h["mean"], h["max"]), (5.0, 7.5, 10.0))
        w = agg["metrics"]["wall"]
        self.assertEqual((w["min"], w["mean"], w["max"]), (20, 40, 60))
        self.assertEqual(agg["sections"][0]["keep"]["mean"], 7.5)
        self.assertEqual(agg["runs"], 3)

    def test_section_questions_added(self):
        _, q, _, _, _ = jr.build_questions("T", "S", "## A\ntext\n## B\ntext", [])
        self.assertEqual(q["sectionwall_s2"]["type"], "noul")
        self.assertEqual(q["sectionwall_s1"]["instructions"],
                         "Is `article.sections.s1` a long run of plain paragraphs with no list, image, table or code block to break it up?")
        self.assertEqual(q["sectionclarity_s1"]["criteria"], jr.SCORES["clarity"][2])
        self.assertEqual(q["sectionclarity_s1"]["instructions"],
                         "How easy is `article.sections.s1` to follow for a curious reader who is not a specialist?")

    def test_review_makes_one_call_per_run(self):
        calls = []

        def fake_post(key, payload, timeout=60):
            calls.append(payload)
            return fake_response(payload["questions"], score=3.0)

        with mock.patch.object(jr, "post_jev", fake_post), contextlib.redirect_stderr(io.StringIO()):
            res = jr.review("T", "S", "Intro\n\n## One\n\ntext", [], "key", runs=3)
        self.assertEqual(len(calls), 3)
        self.assertEqual(calls[0]["model"], "jev-latest")
        self.assertEqual(res["metrics"]["headline"]["mean"], 7.5)

    def test_missing_answer_is_an_error(self):
        _, q, secs, sids, hids = jr.build_questions("T", "S", "x", [])
        res = fake_response(q)
        del res["answers"]["headline"]
        with self.assertRaises(jr.ReviewError):
            jr.parse_run(res, q, jr.SCORES, jr.CHECKS, secs, sids, [], hids)


class Config(unittest.TestCase):
    def test_merge(self):
        cfg = {"targets": {"headline": 8, "wall": {"max": 20}, "ai": None, "jargon": {"max": 30}},
               "checks": {"jargon": ["Jargon", "Does `article` use jargon?"]},
               "scores": {"tone": {"label": "Tone", "instructions": "Is the tone friendly?", "criteria": ["no", "mid", "yes"]}}}
        scores, checks, targets = jr.apply_config(cfg)
        self.assertEqual(targets["headline"], 8)
        self.assertEqual(targets["wall"], {"max": 20})
        self.assertNotIn("ai", targets)
        self.assertEqual(targets["opening"], 7)  # untouched built-in
        self.assertIn("jargon", checks)
        self.assertIn("tone", scores)
        self.assertNotIn("jargon", jr.CHECKS)  # built-ins not mutated

    def test_bad_target(self):
        with self.assertRaises(jr.ReviewError):
            jr.apply_config({"targets": {"headline": "high"}})
        with self.assertRaises(jr.ReviewError):
            jr.apply_config({"targets": {"nothing": 5}})

    def test_example_file_loads(self):
        path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "examples", "config.json")
        _, checks, targets = jr.apply_config(jr.load_config(path))
        self.assertIn("jargon", checks)
        self.assertEqual(targets["ai"], {"max": 40})


class ApiKey(unittest.TestCase):
    def test_env_var_wins(self):
        with mock.patch.dict(os.environ, {"JEV_API_KEY": "from-env"}):
            self.assertEqual(jr.find_api_key("."), "from-env")

    def test_walks_up_to_nearest_env(self):
        with tempfile.TemporaryDirectory() as d:
            deep = os.path.join(d, "a", "b")
            os.makedirs(deep)
            with open(os.path.join(d, ".env"), "w") as f:
                f.write("OTHER=1\nexport JEV_API_KEY=\"abc123\"\n")
            env = {k: v for k, v in os.environ.items() if k != "JEV_API_KEY"}
            with mock.patch.dict(os.environ, env, clear=True):
                self.assertEqual(jr.find_api_key(deep), "abc123")
                with open(os.path.join(d, "a", ".env"), "w") as f:
                    f.write("JEV_API_KEY=nearer\n")
                self.assertEqual(jr.find_api_key(deep), "nearer")

    def test_missing_key_errors(self):
        with tempfile.TemporaryDirectory() as d:
            env = {k: v for k, v in os.environ.items() if k != "JEV_API_KEY"}
            with mock.patch.dict(os.environ, env, clear=True):
                # an unrelated .env above the temp dir could exist; only assert when none holds a key
                try:
                    key = jr.find_api_key(d)
                except jr.ReviewError:
                    key = None
                if key is None:
                    with self.assertRaises(jr.ReviewError):
                        jr.find_api_key(d)


class Output(unittest.TestCase):
    def make_result(self, score, runs=1, spread=0.0):
        agg_metrics = {}
        for k, (label, _, crit) in jr.SCORES.items():
            agg_metrics[k] = {"label": label, "kind": "score", "level": crit[3], "mean": score,
                              "min": round(score - spread, 1), "max": round(score + spread, 1)}
        for k, (label, _) in jr.CHECKS.items():
            v = 80 if k in ("promise", "ending") else 20
            agg_metrics[k] = {"label": label, "kind": "check", "mean": v, "min": v, "max": v}
        return {"model": "jev-latest", "runs": runs, "inputTokens": [12345] * runs, "metrics": agg_metrics,
                "sections": [{"heading": "One", "keep": {"mean": 6.1}, "clarity": {"mean": 6.5}, "wall": {"mean": 72}}],
                "headlines": []}

    def test_report_text(self):
        text = jr.format_report(self.make_result(7.5, runs=3, spread=0.2), jr.TARGETS, jr.PRICE_PER_MTOK)
        self.assertIn("7.5/10 (7.3-7.7)", text)
        self.assertIn("keep  6.1  clarity  6.5  wall  72%  One", text)
        self.assertIn("TARGETS MET", text)
        self.assertIn("total: input tokens 37,035", text)
        single = jr.format_report(self.make_result(7.5), jr.TARGETS, 0.042)
        self.assertIn("input tokens 12,345 · about $0.0005 at $0.042 per million input tokens (output is free)", single)

    def test_report_miss_and_no_targets(self):
        text = jr.format_report(self.make_result(5.0), jr.TARGETS, 0.042)
        self.assertIn("MISSED:", text)
        self.assertIn("MISS (target >= 7)", text)
        plain = jr.format_report(self.make_result(5.0), None, 0.042)
        self.assertNotIn("MISSED", plain)
        self.assertNotIn("TARGETS MET", plain)

    def test_compare_table(self):
        names = ["a.md", "b.md"]
        table = jr.format_compare(names, [self.make_result(8.0), self.make_result(6.0)], jr.TARGETS, 0.042)
        first = table.splitlines()[0]
        self.assertTrue(first.startswith("Metric"))
        self.assertIn("a.md", first)
        self.assertTrue(first.rstrip().endswith("Target"))
        self.assertIn("8.0 ok", table)
        self.assertIn("6.0 MISS", table)
        self.assertIn(">= 7", table)
        self.assertIn("<= 30", table)
        last = [l for l in table.splitlines() if l.startswith("All targets")][0]
        self.assertIn("PASS", last)
        self.assertIn("MISS", last)

    def test_log_appends(self):
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "log.md")
            with open(p, "w", encoding="utf-8") as f:
                f.write("# existing\n")
            jr.write_log(p, "draft 1", "line one\nline two")
            jr.write_log(p, "draft 2", "other")
            with open(p, encoding="utf-8") as f:
                content = f.read()
            self.assertTrue(content.startswith("# existing\n"))
            self.assertIn("## draft 1\n```text\nline one\nline two\n```\n\n## draft 2\n", content)


class Cli(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.a = os.path.join(self.tmp.name, "a.md")
        self.b = os.path.join(self.tmp.name, "b.md")
        for p in (self.a, self.b):
            with open(p, "w", encoding="utf-8") as f:
                f.write(ARTICLE)
        patcher = mock.patch.dict(os.environ, {"JEV_API_KEY": "test"})
        patcher.start()
        self.addCleanup(patcher.stop)

    def run_cli(self, argv, score=3.2, noul=0.2, per_file=None):
        calls = []

        def fake_post(key, payload, timeout=60):
            calls.append(payload)
            s = per_file[(len(calls) - 1) % len(per_file)] if per_file else score
            return fake_response(payload["questions"], score=s, noul=noul)

        out, err = io.StringIO(), io.StringIO()
        with mock.patch.object(jr, "post_jev", fake_post), contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = jr.main(argv)
        return code, out.getvalue(), err.getvalue(), calls

    def test_pass_exit_0(self):
        code, out, _, calls = self.run_cli([self.a])
        self.assertEqual(code, 0)
        self.assertEqual(len(calls), 1)
        self.assertIn("TARGETS MET", out)

    def test_miss_exit_1_and_no_targets(self):
        self.assertEqual(self.run_cli([self.a], score=1.0)[0], 1)
        self.assertEqual(self.run_cli([self.a, "--no-targets"], score=1.0)[0], 0)

    def test_compare_exit_codes(self):
        code, out, _, calls = self.run_cli(["--compare", self.a, self.b], per_file=[1.0, 3.2])
        self.assertEqual(code, 0)  # b passes
        self.assertEqual(len(calls), 2)
        self.assertIn("a.md", out)
        self.assertEqual(self.run_cli(["--compare", self.a, self.b], score=1.0)[0], 1)

    def test_json_and_log(self):
        log = os.path.join(self.tmp.name, "log.md")
        code, out, _, _ = self.run_cli([self.a, "--runs", "2", "--json", "--log", log, "--label", "v1"])
        data = json.loads(out)
        self.assertEqual(data["runs"], 2)
        self.assertEqual(data["metrics"]["headline"]["mean"], 8.0)
        self.assertIn("cost", data)
        with open(log, encoding="utf-8") as f:
            self.assertTrue(f.read().startswith("## v1\n```text\n"))

    def test_usage_errors_exit_2(self):
        self.assertEqual(self._code([]), 2)
        self.assertEqual(self._code([self.a, "--runs", "0"]), 2)
        self.assertEqual(self._code([os.path.join(self.tmp.name, "nope.md")]), 2)

    def _code(self, argv):
        with contextlib.redirect_stderr(io.StringIO()):
            try:
                return jr.main(argv)
            except SystemExit as e:  # argparse
                return e.code


class SharedQuestions(unittest.TestCase):
    """questions.json (read by the Rust version) must match the built-in defaults."""

    def test_questions_json_matches_defaults(self):
        path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "questions.json")
        with open(path, encoding="utf-8") as f:
            data = json.load(f)
        scores = {k: (v["label"], v["instructions"], v["criteria"]) for k, v in data["scores"].items()}
        checks = {k: (v["label"], v["instructions"]) for k, v in data["checks"].items()}
        self.assertEqual(scores, jr.SCORES)
        self.assertEqual(list(scores), list(jr.SCORES))
        self.assertEqual(checks, jr.CHECKS)
        self.assertEqual(list(checks), list(jr.CHECKS))
        self.assertEqual(data["section_levels"], jr.SECTION_LEVELS)
        self.assertEqual(data["section_questions"], jr.SECTION_QUESTIONS)
        self.assertEqual(data["targets"], jr.TARGETS)
        self.assertEqual(list(data["targets"]), list(jr.TARGETS))


if __name__ == "__main__":
    unittest.main()
