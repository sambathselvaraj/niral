#!/bin/sh
# Starts the image that Compose names, with an empty database, and signs in as an administrator.
# For GitHub's checks: it leaves the containers and their data behind.
set -eu
REPORTER_SECRET_KEY=$(openssl rand -base64 32)
export REPORTER_SECRET_KEY
docker compose up -d --no-build --pull missing
ask() { curl --silent --show-error --fail --retry 30 --retry-delay 2 --retry-all-errors "$@"; }
ask http://localhost:8080/api/health
ask http://localhost:8080/ | grep -qi "<!doctype html>"
password=$(openssl rand -hex 16)
docker compose exec -T -e REPORTER_ADMIN_PASSWORD="$password" app reporter-server create-admin admin
curl --silent --show-error --fail http://localhost:8080/api/session \
  -H "Origin: http://localhost:8080" --json "{\"username\":\"admin\",\"password\":\"$password\"}"
# What is inside has to come with its licenses.
docker compose exec -T app sh -c 'cd /usr/share/doc/niral && test -s LICENSE && test -s fonts.txt \
  && grep -q "^## axum " server.md && grep -q "^## react " web.md'
