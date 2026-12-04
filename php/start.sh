#!/bin/sh
# Migrate, seed, and run the app and its Reverb server side by side.
set -e
cd /app
rm -f database/database.sqlite && touch database/database.sqlite
php artisan migrate --force --quiet
php artisan db:seed --force --quiet
php artisan reverb:start --host=0.0.0.0 --port="${REVERB_SERVER_PORT:-8080}" &
exec php artisan serve --host=0.0.0.0 --port="${SERVER_PORT:-8000}" --no-reload
