# syntax=docker/dockerfile:1
#
# The executable as the shared service, for a platform that runs containers. Build it in a directory
# that holds nothing but this file and the executable of Linux for x86-64:
#
#   docker build --platform linux/amd64 -t <registry>/tenkacloud:<release> .
#
# It says nothing of the service itself: every setting and secret comes from the platform, as a
# variable such as TENKACLOUD_ADMIN_ORIGIN for the option --admin-origin.

# Certificate authorities, and a user without rights whose directory is /home/nonroot. No shell.
FROM gcr.io/distroless/static-debian12:nonroot@sha256:afa5c872c891853ca7fcf1f12c3edb23f7eeef36189728842dd51042ff57f7ab
COPY tenkacloud /usr/local/bin/tenkacloud
# Only the platform's own network reaches the container.
ENV TENKACLOUD_BIND=0.0.0.0 TENKACLOUD_HOME=/home/nonroot/tenkacloud
# The catalog is unpacked here at every start. Nothing in it has to be kept.
VOLUME ["/home/nonroot"]
EXPOSE 5174 5175
ENTRYPOINT ["/usr/local/bin/tenkacloud", "cloud", "serve"]
