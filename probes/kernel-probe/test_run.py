import contextlib
import io
import os
import sys
import unittest

import run


class BuildReportingTests(unittest.TestCase):
    def test_build_exit_uses_diagnostic(self):
        cases = (
            ("error[E0107]: expected 1 generic argument", "BINDING"),
            ("query.cpp:42:7: error: invalid operand", "BINDING"),
            ("No space left on device", "ENV"),
            ("Compatibility with CMake < 3.5 has been removed", "ENV"),
        )
        for message, kind in cases:
            with self.subTest(message=message):
                stdout, stderr = io.StringIO(), io.StringIO()
                args = [sys.executable, "-c", "import sys; print(sys.argv[1]); sys.exit(1)", message]
                with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
                    self.assertEqual(run.build(args, os.environ, "test", "probe", 10), 1)
                self.assertIn(f"status=fail class={kind}", stdout.getvalue())
                self.assertIn(message, stderr.getvalue())

    def test_unknown_diagnostic_is_marked_unclassified(self):
        kind, detail = run.classify_build_failure("unexpected subprocess exit")
        self.assertEqual(kind, "BINDING")
        self.assertIn("unclassified", detail)


if __name__ == "__main__":
    unittest.main()
