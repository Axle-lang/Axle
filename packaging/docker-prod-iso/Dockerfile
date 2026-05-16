FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates curl gnupg lld-14 \
    && rm -rf /var/lib/apt/lists/*

RUN install -m 0755 -d /etc/apt/keyrings \
 && curl -fsSL https://apt.axle-lang.dev/key.asc | gpg --dearmor -o /etc/apt/keyrings/axle.gpg \
 && echo "deb [signed-by=/etc/apt/keyrings/axle.gpg arch=amd64] https://apt.axle-lang.dev stable main" \
      > /etc/apt/sources.list.d/axle.list \
 && apt-get update \
 && apt-get install -y hyperfine time \
 && apt-get install -y axle \
 && rm -rf /var/lib/apt/lists/* \
 && axle --version

WORKDIR /work
ENTRYPOINT ["axle"]
CMD ["--version"]
