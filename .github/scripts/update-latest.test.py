import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import textwrap
import unittest

import yaml


class TestPromotion(unittest.TestCase):
    def test_registry_tags(self):
        workflow = Path(__file__).resolve().parents[1] / "workflows/update-latest.yml"
        steps = yaml.safe_load(workflow.read_text())["jobs"]["tag-in-registry"]["steps"]
        update = next(step["run"] for step in steps if step.get("name") == "Update tag")
        record_calls = """pn() {
            if [[ $1 == dist-tag ]]; then
                "$PYTHON" -c 'import json, sys; print(json.dumps(sys.argv[1:]))' "$@"
            fi
        }
        """
        for major, packages in [
            (11, ["pnpm", "@pnpm/exe"]),
            (12, ["pnpm", "@pnpm/exe", "@pnpm/napi"]),
            (13, ["pnpm", "@pnpm/napi"]),
        ]:
            version = f"{major}.2.0"
            line = f"latest-{major}"
            for tag, tags in [(line, [line]), ("latest", [line, "latest"]), ("custom", [line, "custom"])]:
                with self.subTest(version=version, tag=tag):
                    registry = "https://example.invalid/"
                    calls = subprocess.check_output(
                        ["bash", "-c", record_calls + update],
                        env=dict(VERSION=version, TAG=tag, REGISTRY=registry, NPM_TOKEN="fixture",
                                 PYTHON=sys.executable),
                        text=True,
                    )
                    self.assertCountEqual(
                        map(json.loads, calls.splitlines()),
                        [["dist-tag", "add", f"{package}@{version}", target, f"--registry={registry}"]
                         for package in packages for target in tags],
                    )

    def test_upgrade_check_wrappers(self):
        workflow = Path(__file__).resolve().parents[1] / "workflows/update-latest.yml"
        steps = yaml.safe_load(workflow.read_text())["jobs"]["verify-upgrade"]["steps"]
        verify = next(step["run"] for step in steps if step.get("name") == "Verify upgrading onto the new version")
        # `pn add` installs a `pnpm` that reports $FROM and whose self-update
        # links one reporting the target version, so the loop runs to the end
        # and every package it installs is recorded.
        fake_pnpm = r"""pn() {
            case $1 in
                view)
                    case $2 in
                        pnpm@latest-*) [ -n "$LATEST_LINE" ] && echo "$LATEST_LINE" ;;
                        *) echo "$LATEST" ;;
                    esac
                    ;;
                add)
                    echo "INSTALL $2"
                    mkdir -p "$4/node_modules/.bin"
                    cat >"$4/node_modules/.bin/pnpm" <<FAKE
#!/bin/sh
if [ "\$1" = self-update ]; then
  mkdir -p "\$PNPM_HOME/bin"
  printf '#!/bin/sh\n[ "\$1" != --version ] || echo %s\n' "\$2" >"\$PNPM_HOME/bin/pnpm"
  chmod +x "\$PNPM_HOME/bin/pnpm"
else
  echo ${2##*@}
fi
FAKE
                    chmod +x "$4/node_modules/.bin/pnpm"
                    ;;
            esac
        }
        """
        for version, latest_line, latest, installed in [
            ("12.3.0", "12.2.0", "12.2.0", ["pnpm@12.2.0", "@pnpm/exe@12.2.0"]),
            ("13.0.0", "", "12.2.0", ["pnpm@12.2.0", "@pnpm/exe@12.2.0"]),
            ("13.1.0", "13.0.0", "13.0.0", ["pnpm@13.0.0"]),
        ]:
            with self.subTest(version=version, latest_line=latest_line):
                output = subprocess.check_output(
                    ["bash", "-c", fake_pnpm + verify],
                    env=dict(VERSION=version, LATEST_LINE=latest_line, LATEST=latest,
                             REGISTRY="https://example.invalid/", PATH="/usr/bin:/bin"),
                    text=True,
                )
                self.assertEqual(
                    [line.removeprefix("INSTALL ") for line in output.splitlines() if line.startswith("INSTALL ")],
                    installed,
                )


    def test_upgrade_gate_runs_doctor_only_where_offline_is_supported(self):
        workflow = Path(__file__).resolve().parents[1] / "workflows/update-latest.yml"
        steps = yaml.safe_load(workflow.read_text())["jobs"]["verify-upgrade"]["steps"]
        verify = next(step["run"] for step in steps if step.get("name") == "Verify upgrading onto the new version")
        # A stub pnpm that reports the version stored next to it, installs a
        # copy of itself for the target on self-update, and has a doctor that
        # behaves as $DOCTOR picks.
        stub_pnpm = r"""#!/usr/bin/env bash
        case "$1" in
          --version) cat "$0.version" ;;
          self-update)
            mkdir -p "$PNPM_HOME"
            cp "$0" "$PNPM_HOME/pnpm"
            echo "$2" >"$PNPM_HOME/pnpm.version" ;;
          doctor)
            case "$DOCTOR:$2" in
              missing:*) echo "Unknown command" >&2; exit 1 ;;
              old:--help) echo "Usage: pnpm doctor [options]" ;;
              old:*) echo "Unknown option: '${2#--}'" >&2; exit 1 ;;
              *:--help) echo "  --offline  Skip checks that need network access." ;;
              *:--offline) echo "doctor --offline" >>"$CALLS"; [ "$DOCTOR" = pass ] ;;
            esac ;;
        esac
        """
        # `pn` stands in for the release tool that installs the current release.
        pn = """pn() {
            case "$1" in
              view) echo 10.0.0 ;;
              add)
                while [[ $1 != --dir ]]; do shift; done
                mkdir -p "$2/node_modules/.bin"
                cp "$STUB" "$2/node_modules/.bin/pnpm"
                echo 10.0.0 >"$2/node_modules/.bin/pnpm.version" ;;
            esac
        }
        """
        for doctor, succeeds, doctor_runs in [
            ("missing", True, 0),
            # v10's doctor exists but rejects --offline.
            ("old", True, 0),
            ("pass", True, 2),
            ("fail", False, 1),
        ]:
            with self.subTest(doctor=doctor), tempfile.TemporaryDirectory() as tmp:
                stub = Path(tmp) / "pnpm-stub"
                stub.write_text(textwrap.dedent(stub_pnpm))
                stub.chmod(0o755)
                calls = Path(tmp) / "calls"
                calls.touch()
                result = subprocess.run(
                    ["bash", "-c", pn + verify],
                    env=dict(os.environ, VERSION="10.0.1", REGISTRY="https://example.invalid/",
                             DOCTOR=doctor, CALLS=str(calls), STUB=str(stub), TMPDIR=tmp),
                    capture_output=True,
                    text=True,
                )
                self.assertEqual(result.returncode == 0, succeeds, result.stdout + result.stderr)
                self.assertEqual(calls.read_text().count("doctor --offline"), doctor_runs)


if __name__ == "__main__":
    unittest.main()
