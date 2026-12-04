# Builds the extension and loads it into a stock PHP, to check it runs.
FROM php:8.4-cli AS build
RUN apt-get update && apt-get install -y --no-install-recommends clang libclang-dev curl ca-certificates git unzip \
    && rm -rf /var/lib/apt/lists/*
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
ENV PATH=/root/.cargo/bin:$PATH
WORKDIR /ext
# The dependencies build in their own layer, so a change to src/ doesn't
# rebuild them.
COPY Cargo.toml Cargo.lock* ./
RUN mkdir src && echo "" > src/lib.rs && cargo build --release && rm -rf src
COPY src ./src
RUN touch src/lib.rs && cargo build --release && cp target/release/libyrby.so /yrby.so

FROM php:8.4-cli
COPY --from=build /yrby.so /tmp/yrby.so
RUN cp /tmp/yrby.so "$(php-config --extension-dir)/yrby.so" && echo "extension=yrby.so" > /usr/local/etc/php/conf.d/yrby.ini
