#!/bin/sh
# Run only the disposable CTFd application and plugin tests. No host mounts or network at runtime.
set -eu
cd "$(dirname "$0")"
for version in 3.8.2 3.8.9; do
    case "$version" in
        3.8.2) digest=870e396fddf8dd1273252bae5842bda96e45d5ebbe83d1d737ef76c513055619 ;;
        3.8.9) digest=84aff1e50b6a6f931b5da90c6f5b7c623ba4583217a9b00e9d4c1b7c53b9739f ;;
    esac
    image=$(docker build --network none --quiet -f - . <<EOF
FROM ctfd/ctfd:$version@sha256:$digest
COPY --chown=1001:1001 tenkacloud /opt/CTFd/CTFd/plugins/tenkacloud
COPY --chown=1001:1001 tests /opt/CTFd/tc_tests
ENV PYTHONPATH=/opt/CTFd
EOF
    )
    printf 'Testing CTFd %s\n' "$version"
    docker run --rm --network none --entrypoint python "$image" -m unittest discover -s tc_tests
done
