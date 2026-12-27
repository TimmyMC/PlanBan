# The box that a trial runs in. Everything here comes from trunk. start.sh adds the program and
# its sample project from the pull request.
FROM node:22-trixie-slim

# Chromium only turns a captured screen into a picture. It runs in here because the program
# decides what is on that screen.
RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates chromium curl fonts-dejavu-core git procps \
  && rm -rf /var/lib/apt/lists/*

# To update Rex, take the address and checksum of rex-linux-amd64.tar.gz from
# https://blob.superlogical.com/api/releases/rex/preview
# This is 1.1.0-preview.4.
ARG REX_URL=https://blob.superlogical.com/download/rex/preview/7d21151e83b8e4add3ca8c690a676058c9d47a90/rex-linux-amd64.tar.gz
ARG REX_SHA256=72d7f048dcc5c49496a45f9fd1399664519442bbaf989ec31283f5bc3dd54eb6
RUN curl -fsSL --retry 3 "$REX_URL" -o /tmp/rex.tar.gz \
  && echo "$REX_SHA256  /tmp/rex.tar.gz" | sha256sum -c - \
  && tar -xzf /tmp/rex.tar.gz -C /tmp \
  && install "$(find /tmp -type f -name rex | head -1)" /usr/local/bin/rex \
  && rm -rf /tmp/* \
  && rex version

COPY rex.mjs /opt/rex.mjs
RUN mkdir /trial && chown node /trial
USER node
WORKDIR /trial
ENV CLABBY_REX="node /opt/rex.mjs" TERM=xterm-256color LANG=C.UTF-8 PATH="/trial:$PATH"
CMD ["sleep", "infinity"]
