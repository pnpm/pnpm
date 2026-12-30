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

try:
    while time.monotonic() < deadline:
        # macOS can discard unread output on the last slave close. Keep our
        # slave open and drain queued bytes after exit without waiting for EOF.
        exited = process.poll() is not None
        if not select.select([master], [], [], 0 if exited else 0.1)[0]:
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
        if not exited and not approved and prompt in output:
            os.write(master, answer)
            approved = True
    else:
        raise TimeoutError("interactive command did not finish within 60 seconds")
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
