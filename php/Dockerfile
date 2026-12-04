# The demo app on Laravel (PHP), for the end-to-end tests: PHP with the yrby
# extension, a fresh Laravel app with Reverb, the package from ./php, and
# the demo's models, routes and views from ./php/example.
#
#   docker build -f php/Dockerfile -t yrby-laravel-php .   (from the repository root)

FROM php:8.4-cli AS extension
RUN apt-get update && apt-get install -y --no-install-recommends clang libclang-dev curl ca-certificates \
    && rm -rf /var/lib/apt/lists/*
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
ENV PATH=/root/.cargo/bin:$PATH
WORKDIR /ext
# The dependencies build in their own layer, so a change to src/ doesn't
# rebuild them.
COPY php/ext/Cargo.toml php/ext/Cargo.lock* ./
RUN mkdir src && echo "" > src/lib.rs && cargo build --release && rm -rf src
COPY php/ext/src ./src
RUN touch src/lib.rs && cargo build --release && cp target/release/libyrby.so /yrby.so

FROM php:8.4-cli
RUN apt-get update && apt-get install -y --no-install-recommends git unzip sqlite3 \
    && rm -rf /var/lib/apt/lists/* && docker-php-ext-install pcntl
COPY --from=composer:2 /usr/bin/composer /usr/bin/composer
COPY --from=extension /yrby.so /tmp/yrby.so
RUN cp /tmp/yrby.so "$(php-config --extension-dir)/yrby.so" && echo "extension=yrby.so" > /usr/local/etc/php/conf.d/yrby.ini

RUN composer create-project laravel/laravel /app --no-interaction --prefer-dist
WORKDIR /app
RUN composer require laravel/reverb --no-interaction

# The package, installed the way an app would install it from Packagist.
COPY php/composer.json /package/composer.json
COPY php/src /package/src
COPY php/config /package/config
COPY php/database /package/database
RUN composer config repositories.yrby '{"type": "path", "url": "/package", "options": {"symlink": false}}' \
    && composer require jpcamara/yrby-laravel:@dev --no-interaction

# The demo: its models, policy, controllers, routes and views, and the
# page's JavaScript, which is the same bundle the Laravel Rust demo serves.
COPY php/example/ /app/
COPY examples/demo/public/build /app/public/build
# Several PHP workers write to the SQLite file at once.
RUN sed -i "s/'busy_timeout' => null/'busy_timeout' => 5000/; s/'journal_mode' => null/'journal_mode' => 'wal'/" config/database.php \
    && rm -f database/migrations/*create_cache_table.php database/migrations/*create_jobs_table.php

COPY php/start.sh /start.sh
CMD ["sh", "/start.sh"]
