#!/bin/sh
# Create a development tenant and API key in the control plane's SQLite
# database, for the local compose stack only.
#
# The control plane has no HTTP endpoint for creating tenants yet, so this
# writes the same rows Database::create_tenant would (crates/voicegate-control/src/db.rs):
# a tenant, an api_keys row and default rate limits. The key is stored as
# base64(sha256(key)), which is how the control plane hashes keys.
#
# Re-running it is safe. If VOICEGATE_DEV_API_KEY changed, the stored hash is
# updated so the new key works and the old one stops working.
set -eu

db="${VOICEGATE_DB_PATH:-/data/voicegate.db}"
key="${VOICEGATE_DEV_API_KEY:?VOICEGATE_DEV_API_KEY is not set}"
email="dev@localhost"
tenant_id="tenant_dev"

case "$key" in
  voicegate_*) ;;
  *) echo "VOICEGATE_DEV_API_KEY must start with voicegate_" >&2; exit 1 ;;
esac
case "$key" in
  *[!A-Za-z0-9_]*) echo "VOICEGATE_DEV_API_KEY may only contain letters, digits and _" >&2; exit 1 ;;
esac

# Wait for the control plane to run its migrations (PRAGMA user_version 2 is
# the usage accounting rework, which removed the plan and balance columns).
i=0
until [ "$(sqlite3 "$db" "PRAGMA user_version;" 2>/dev/null || echo 0)" -ge 2 ]; do
  i=$((i + 1))
  if [ "$i" -ge 30 ]; then
    echo "control plane migrations not applied in $db after 30 tries" >&2
    exit 1
  fi
  sleep 1
done

# sha256 -> raw bytes -> base64, with coreutils only.
hash="$(printf '%s' "$key" | sha256sum | cut -d' ' -f1 | tr 'a-f' 'A-F' | basenc --base16 -d | base64)"
now="$(date +%s)"

sqlite3 "$db" <<SQL
.timeout 5000
INSERT INTO tenants (id, email, api_key_hash, created_at, updated_at)
  VALUES ('$tenant_id', '$email', '$hash', $now, $now)
  ON CONFLICT(id) DO UPDATE SET api_key_hash = excluded.api_key_hash, updated_at = excluded.updated_at;
INSERT INTO api_keys (id, tenant_id, key_hash, name, created_at)
  VALUES ('key_dev', '$tenant_id', '$hash', 'Local development', $now)
  ON CONFLICT(id) DO UPDATE SET key_hash = excluded.key_hash, revoked_at = NULL;
INSERT OR IGNORE INTO rate_limits (tenant_id) VALUES ('$tenant_id');
SQL

echo "Development tenant '$tenant_id' is ready. Use the API key from VOICEGATE_DEV_API_KEY in your .env."
