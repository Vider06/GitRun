from __future__ import annotations

import importlib.util
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "ci" / "workflow_contracts.py"
SPEC = importlib.util.spec_from_file_location("workflow_contracts", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class WorkflowContractCommentTests(unittest.TestCase):
    def test_column_zero_comment_does_not_hide_later_step_commands(self) -> None:
        workflow = """name: contract
jobs:
  ci:
    steps:
      - name: bootstrap
        run: python3 scripts/ci/ci-workflow.py bootstrap
# This comment must not terminate the steps scan.
      - name: forbidden shell
        run: echo forbidden
  summary:
    steps:
      - name: summary
        run: python3 scripts/ci/ci-workflow.py summary
"""
        errors = MODULE.ci_execution_contract_errors(workflow)
        self.assertIn(
            "every CI workflow run step must invoke a Python entry point", errors
        )


class MatrixParallelismContractTests(unittest.TestCase):
    @staticmethod
    def helper():
        helper_path = (
            Path(__file__).resolve().parents[1] / "ci" / "workflow_contracts.py"
        )
        spec = importlib.util.spec_from_file_location("matrix_contracts", helper_path)
        assert spec is not None and spec.loader is not None
        helper = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(helper)
        return helper

    def test_flow_style_strategy_mapping_with_excess_parallelism_is_rejected(
        self,
    ) -> None:
        workflow = "jobs:\\n  build:\\n    strategy: {matrix: {os: [linux]}, max-parallel: 40}\\n  summary:\\n    steps: []\\n"
        self.assertEqual(
            len(self.helper().ci_matrix_parallelism_contract_errors(workflow)), 1
        )

    def test_block_style_strategy_mapping_with_correct_parallelism_is_accepted(
        self,
    ) -> None:
        workflow = "jobs:\\n  build:\\n    strategy:\\n      matrix:\\n        os: [linux]\\n      max-parallel: 4\\n  summary:\\n    steps: []\\n"
        self.assertEqual(
            self.helper().ci_matrix_parallelism_contract_errors(workflow), []
        )


if __name__ == "__main__":
    unittest.main()
