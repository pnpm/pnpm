import errno
import os
import pty
import select
import subprocess
import sys
import time


master, slave = pty.openpty()
process = subprocess.Popen(sys.argv[1:], stdin=slave, stdout=slave, stderr=slave)
output = bytearray()
approved = False
prompt = os.environ.get("PNPM_TEST_PROMPT_TEXT", "proceed with the install?").encode()
answer = os.environ.get("PNPM_TEST_PROMPT_ANSWER", "y").encode()
deadline = time.monotonic() + 60
exited = False

try:
    while True:
        now = time.monotonic()
        if not exited and process.poll() is not None:
            # Keep the slave open while draining to avoid losing output on macOS.
            # A descendant that keeps writing must not hold the test open.
            exited = True
            deadline = now + 1
        if now >= deadline:
            if exited:
                break
            raise TimeoutError("interactive command did not finish within 60 seconds")
        timeout = 0 if exited else min(0.1, deadline - now)
        if not select.select([master], [], [], timeout)[0]:
            if exited:
                break
            continue
        try:
            chunk = os.read(master, 65536)
        except OSError as error:
            if error.errno == errno.EIO:
                break
            raise
        if not chunk:
            break
        output.extend(chunk)
        if not exited and not approved and prompt in output and process.poll() is None:
            os.write(master, answer)
            approved = True
    process.wait(timeout=5)
finally:
    if process.poll() is None:
        process.kill()
    process.wait()
    os.close(slave)
    os.close(master)
    sys.stdout.buffer.write(output)

if process.returncode < 0:
    print(f"interactive command terminated by signal {-process.returncode}", file=sys.stderr)
sys.exit(process.returncode)
