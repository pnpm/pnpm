#!/usr/bin/env bash
# Runs pnpr's PostgreSQL and MySQL tests against servers that pnpz installs
# from `pnpz.yaml`. Arguments go to the test runner.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
cd "$root"

cargo build --locked -p pnpz
pnpz="${CARGO_TARGET_DIR:-$root/target}/debug/pnpz"

free_port() {
  node -e "const server = require('node:net').createServer().listen(0, '127.0.0.1', () => { console.log(server.address().port); server.close() })"
}

work=$(mktemp -d)
postgres_port=$(free_port)
mysql_port=$(free_port)

mysql_admin() {
  "$pnpz" run mysqladmin --no-defaults --protocol=tcp --host=127.0.0.1 --port="$mysql_port" --user=root "$@"
}

stop_servers() {
  "$pnpz" run pg_ctl -D "$work/postgres" -m immediate stop >/dev/null 2>&1 || true
  mysql_admin shutdown >/dev/null 2>&1 || true
  wait
  rm -rf "$work"
}
trap stop_servers EXIT

# Prints the log of a server that failed to start.
started() {
  local log=$1
  shift
  "$@" >"$log" 2>&1 || { cat "$log" >&2; return 1; }
}

"$pnpz" install --frozen

started "$work/initdb.log" "$pnpz" run initdb -D "$work/postgres" --username=postgres --auth=trust
# Both data directories are deleted on exit, so neither server syncs to disk.
started "$work/pg_ctl.log" "$pnpz" run pg_ctl -D "$work/postgres" -l "$work/postgres.log" -w start \
  -o "-p $postgres_port -c listen_addresses=127.0.0.1 -c unix_socket_directories='' -c fsync=off"

# `--no-defaults` keeps mysqld from reading the host's /etc/my.cnf, which on
# a machine with MariaDB holds options MySQL rejects.
started "$work/mysql-init.log" "$pnpz" run mysqld --no-defaults --initialize-insecure --datadir="$work/mysql"
"$pnpz" run mysqld --no-defaults --datadir="$work/mysql" --port="$mysql_port" --bind-address=127.0.0.1 \
  --socket="$work/mysql.sock" --mysqlx=OFF --skip-log-bin --innodb-flush-log-at-trx-commit=0 \
  --innodb-doublewrite=OFF >"$work/mysql.log" 2>&1 &
for _ in $(seq 120); do
  mysql_admin ping >/dev/null 2>&1 && break
  sleep 0.5
done
mysql_admin ping >/dev/null 2>&1 || { cat "$work/mysql.log" >&2; exit 1; }

# CI runs these tests eight at a time. Some of them time out under more load.
NEXTEST_TEST_THREADS="${NEXTEST_TEST_THREADS:-8}" \
PNPR_TEST_POSTGRES_URL="postgres://postgres@127.0.0.1:$postgres_port/postgres" \
PNPR_TEST_MYSQL_URL="mysql://root@127.0.0.1:$mysql_port/mysql" \
  node pnpm/scripts/run-rust-tests.mjs -p 'pnpr*' \
  -E 'test(on_postgres::) | test(on_mysql)' --run-ignored ignored-only "$@"
