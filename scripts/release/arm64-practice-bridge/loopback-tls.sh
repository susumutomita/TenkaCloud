#!/usr/bin/env bash
# Issue a one-day certificate for the loopback fixture and trust it only in the
# browser profile under this HOME. The issuer key is deleted before use.
set -euo pipefail
umask 077
[[ $# == 1 && -n ${XDG_DATA_HOME:-} && "$XDG_DATA_HOME" == "$HOME"/* ]]
readonly tls=$1
mkdir -m 700 "$tls"
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj '/CN=ARM64 candidate ephemeral issuer' \
  -addext 'basicConstraints=critical,CA:TRUE' -addext 'keyUsage=critical,keyCertSign,cRLSign' \
  -keyout "$tls/issuer-key.pem" -out "$tls/issuer.pem" >"$tls/openssl.log" 2>&1
openssl req -new -newkey rsa:2048 -nodes -subj '/CN=127.0.0.1' -keyout "$tls/server-key.pem" -out "$tls/server.csr" \
  >>"$tls/openssl.log" 2>&1
printf '%s\n' 'basicConstraints=critical,CA:FALSE' 'extendedKeyUsage=serverAuth' 'subjectAltName=IP:127.0.0.1' >"$tls/server.ext"
openssl x509 -req -in "$tls/server.csr" -CA "$tls/issuer.pem" -CAkey "$tls/issuer-key.pem" -CAcreateserial -days 1 \
  -sha256 -extfile "$tls/server.ext" -out "$tls/server.pem" >>"$tls/openssl.log" 2>&1
openssl verify -CAfile "$tls/issuer.pem" -verify_ip 127.0.0.1 "$tls/server.pem" >/dev/null
rm -- "$tls/issuer-key.pem"
for db in "$HOME/.pki/nssdb" "$XDG_DATA_HOME/pki/nssdb"; do
  mkdir -p "$db"
  certutil -N --empty-password -d "sql:$db"
  certutil -A -d "sql:$db" -n candidate-proof -t 'C,,' -i "$tls/issuer.pem"
done
