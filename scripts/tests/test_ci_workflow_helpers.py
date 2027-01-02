"""Regression tests for shared CI workflow helpers."""

from __future__ import annotations

import importlib.util
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[2]
MODULE_PATH = ROOT / "scripts" / "ci" / "ci-workflow.py"
SPEC = importlib.util.spec_from_file_location("gitrun_ci_workflow", MODULE_PATH)
assert SPEC is not None and SPEC.loader is not None
CI = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CI)


class VerusArchivePermissionTests(unittest.TestCase):
    def test_executable_mode_is_restored_from_zip_metadata(self) -> None:
        import zipfile

        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            archive_path = root / "verus.zip"
            with zipfile.ZipFile(archive_path, "w") as archive:
                info = zipfile.ZipInfo("verus-x86-linux/rust_verify")
                info.external_attr = 0o100755 << 16
                archive.writestr(info, b"binary")
            extracted = root / "extract"
            extracted.mkdir()
            with zipfile.ZipFile(archive_path) as archive:
                archive.extractall(extracted)
                restored = CI.restore_zip_executable_permissions(
                    archive.infolist(), extracted
                )
            binary = extracted / "verus-x86-linux/rust_verify"
            self.assertIn(binary, restored)
            self.assertTrue(binary.stat().st_mode & 0o111)

    def test_non_executable_zip_member_stays_non_executable(self) -> None:
        import zipfile

        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            archive_path = root / "verus.zip"
            with zipfile.ZipFile(archive_path, "w") as archive:
                info = zipfile.ZipInfo("README")
                info.external_attr = 0o100644 << 16
                archive.writestr(info, b"docs")
            extracted = root / "extract"
            extracted.mkdir()
            with zipfile.ZipFile(archive_path) as archive:
                archive.extractall(extracted)
                restored = CI.restore_zip_executable_permissions(
                    archive.infolist(), extracted
                )
            self.assertEqual(restored, [])


class CacheNoteTests(unittest.TestCase):
    def test_cache_note_accepts_path_objects(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            cache = root / "rustup"
            cache.mkdir()
            (cache / "marker").write_text("cached", encoding="utf-8")
            report = root / "caches.tsv"
            with patch.dict(os.environ, {"CI_CACHES": str(report)}):
                CI.cache_note("toolchain", "primary", "partial", cache)
            row = report.read_text(encoding="utf-8").strip().split("\t")
            self.assertEqual(row[0:2], ["toolchain", "partial"])
            self.assertEqual(row[2], "0.0 MB")

    def test_cache_note_accepts_multiple_paths(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            first = root / "first"
            second = root / "second"
            first.mkdir()
            second.mkdir()
            (first / "one").write_bytes(b"1")
            (second / "two").write_bytes(b"22")
            report = root / "caches.tsv"
            with patch.dict(os.environ, {"CI_CACHES": str(report)}):
                CI.cache_note("registry", "primary", "partial", [first, second])
            self.assertIn(
                "registry\tpartial\t0.0 MB", report.read_text(encoding="utf-8")
            )


class ArchiveMemberTests(unittest.TestCase):
    def test_archive_directory_is_not_selected_as_executable(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            docker_dir = root / "docker"
            docker_dir.mkdir()
            executable = docker_dir / "docker"
            executable.write_bytes(b"docker binary")
            result = CI.find_archive_file(root, "docker", "docker-cli")
            self.assertEqual(result, executable)
            self.assertTrue(result.is_file())

    def test_ambiguous_archive_executables_fail_closed(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for directory in ("one", "two"):
                child = root / directory
                child.mkdir()
                (child / "docker").write_bytes(directory.encode())
            with self.assertRaisesRegex(RuntimeError, "found 2"):
                CI.find_archive_file(root, "docker", "docker-cli")


class WorkflowExecutionContractTests(unittest.TestCase):
    def test_run_step_indentation_is_not_fixed_to_eight_spaces(self) -> None:
        from importlib.util import module_from_spec, spec_from_file_location

        helper_path = ROOT / "scripts" / "ci" / "workflow_contracts.py"
        spec = spec_from_file_location("gitrun_workflow_contracts", helper_path)
        assert spec is not None and spec.loader is not None
        helper = module_from_spec(spec)
        spec.loader.exec_module(helper)

        workflow = """name: test
defaults:
  run:
    shell: bash
jobs:
  build:
    steps:
        - name: bootstrap
          run: python3 scripts/ci/ci-workflow.py bootstrap
  summary:
    steps:
        - name: summary
          run: python3 scripts/ci/ci-workflow.py summary
"""
        self.assertEqual(helper.ci_execution_contract_errors(workflow), [])

    def test_summary_requires_verification_attestation_when_present(self) -> None:
        from importlib.util import module_from_spec, spec_from_file_location

        helper_path = ROOT / "scripts" / "ci" / "workflow_contracts.py"
        spec = spec_from_file_location("gitrun_workflow_summary_contracts", helper_path)
        assert spec is not None and spec.loader is not None
        helper = module_from_spec(spec)
        spec.loader.exec_module(helper)

        workflow = """name: test
jobs:
  bootstrap:
    steps:
      - name: bootstrap
        run: python3 scripts/ci/ci-workflow.py bootstrap
  verification-attestation:
    steps:
      - name: attestation
        run: python3 scripts/ci/ci-workflow.py attestation
  summary:
    needs: cargo-lock
    steps:
      - name: summary
        run: python3 scripts/ci/ci-workflow.py summary
"""
        errors = helper.ci_execution_contract_errors(workflow)
        self.assertTrue(
            any(
                "summary must depend on verification-attestation" in error
                for error in errors
            )
        )
        valid_workflow = workflow.replace(
            "needs: cargo-lock", "needs: verification-attestation"
        )
        self.assertEqual(helper.ci_execution_contract_errors(valid_workflow), [])

    def test_matrix_parallelism_contract_accepts_flow_and_block_mappings(self) -> None:
        from importlib.util import module_from_spec, spec_from_file_location

        helper_path = ROOT / "scripts" / "ci" / "workflow_contracts.py"
        spec = spec_from_file_location("gitrun_matrix_contracts", helper_path)
        assert spec is not None and spec.loader is not None
        helper = module_from_spec(spec)
        spec.loader.exec_module(helper)

        workflow = """name: test
jobs:
  flow: {strategy: {matrix: {os: [linux]}, max-parallel: 4}}
  block:
    strategy:
      matrix:
        os: [linux]
      max-parallel: 4
"""
        self.assertEqual(helper.ci_matrix_parallelism_contract_errors(workflow), [])
        invalid_flow = workflow.replace("max-parallel: 4", "max-parallel: 3", 1)
        self.assertTrue(
            any(
                "flow matrix must set strategy.max-parallel: 4" in error
                for error in helper.ci_matrix_parallelism_contract_errors(invalid_flow)
            )
        )
        invalid_block = workflow.replace(
            "max-parallel: 4", "max-parallel: 2", 1
        ).replace("max-parallel: 4", "max-parallel: 3")
        self.assertTrue(
            any(
                "block matrix must set strategy.max-parallel: 4" in error
                for error in helper.ci_matrix_parallelism_contract_errors(invalid_block)
            )
        )

    def test_unnamed_run_step_is_checked(self) -> None:
        from importlib.util import module_from_spec, spec_from_file_location

        helper_path = ROOT / "scripts" / "ci" / "workflow_contracts.py"
        spec = spec_from_file_location("gitrun_workflow_contracts_unnamed", helper_path)
        assert spec is not None and spec.loader is not None
        helper = module_from_spec(spec)
        spec.loader.exec_module(helper)

        workflow = """name: test
jobs:
  build:
    steps:
      - run: echo unsafe
  summary:
    steps: []
"""
        errors = helper.ci_execution_contract_errors(workflow)
        self.assertTrue(
            any(
                "every CI workflow run step must invoke a Python entry point" in error
                for error in errors
            )
        )

    def test_compound_python_run_step_is_rejected(self) -> None:
        from importlib.util import module_from_spec, spec_from_file_location

        helper_path = ROOT / "scripts" / "ci" / "workflow_contracts.py"
        spec = spec_from_file_location(
            "gitrun_workflow_contracts_compound", helper_path
        )
        assert spec is not None and spec.loader is not None
        helper = module_from_spec(spec)
        spec.loader.exec_module(helper)

        workflow = """name: test
jobs:
  build:
    steps:
      - name: bootstrap
        run: python3 scripts/ci/ci-workflow.py bootstrap
      - run: python3 scripts/ci/ci-workflow.py check && echo unsafe
  summary:
    steps: []
"""
        errors = helper.ci_execution_contract_errors(workflow)
        self.assertTrue(
            any(
                "every CI workflow run step must invoke a Python entry point" in error
                for error in errors
            )
        )


class CargoConsoleJsonTests(unittest.TestCase):
    def test_non_object_json_is_preserved_as_plain_cargo_output(self) -> None:
        output = "42\n[]\nnull\n"
        self.assertEqual(CI.cargo_console_text(output), output)
        CI.cargo_json_annotations(output, render=False)

    def test_formal_cargo_filter_preserves_non_object_json(self) -> None:
        from importlib.util import module_from_spec, spec_from_file_location

        formal_path = ROOT / "scripts" / "ci" / "ci-formal.py"
        spec = spec_from_file_location("gitrun_ci_formal", formal_path)
        assert spec is not None and spec.loader is not None
        formal = module_from_spec(spec)
        spec.loader.exec_module(formal)

        for line in ("42", "[]", "null"):
            original = line + "\n"
            self.assertEqual(formal.cargo_console_line(original), original)

    def test_non_object_json_preserves_command_log_and_failure_result(self) -> None:
        import contextlib
        import io

        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            cargo = root / "cargo"
            cargo.write_text(
                "#!/bin/sh\nprintf '42\\n[]\\nnull\\n'\nexit 7\n",
                encoding="utf-8",
            )
            cargo.chmod(0o755)
            logs = root / "logs"
            steps = root / "steps"
            with patch.dict(
                os.environ,
                {
                    "CI_LOGS": str(logs),
                    "CI_STEPS": str(steps),
                    "CI_TAILS": str(root / "tails"),
                },
                clear=False,
            ):
                with contextlib.redirect_stdout(io.StringIO()):
                    self.assertFalse(
                        CI.run_cargo_group(
                            [("non-object-json", [str(cargo), "--message-format=json"])]
                        )
                    )

            self.assertEqual(
                (logs / "non-object-json.log").read_text(encoding="utf-8"),
                "42\n[]\nnull\n",
            )
            self.assertRegex(
                steps.read_text(encoding="utf-8"),
                r"^non-object-json\tfail\t\d+\n$",
            )


if __name__ == "__main__":
    unittest.main()
