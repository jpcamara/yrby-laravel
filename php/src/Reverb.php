<?php

namespace Yrby\Laravel;

use Illuminate\Broadcasting\PrivateChannel;
use Illuminate\Support\Facades\Broadcast;

/** The app's Reverb connection: where browsers find it, who may join, and sending. */
class Reverb
{
    /** The most base64 characters one broadcast carries, under Reverb's 10 KB publish limit. */
    private const MAX_PART_CHARS = 6000;

    /** Reverb's limit on a channel name, `private-` included. */
    public const MAX_CHANNEL_NAME = 200;

    /** The connection's settings, or null when broadcasting doesn't go to Reverb. */
    public static function settings(): ?array
    {
        $name = config('broadcasting.default');
        $connection = config("broadcasting.connections.{$name}");

        return ($connection['driver'] ?? null) === 'reverb' ? $connection : null;
    }

    /**
     * What a browser needs to connect: the public key and where the server
     * is. Never the secret. The page needs no Echo setup of its own.
     */
    public static function browser(): ?array
    {
        $settings = self::settings();
        if ($settings === null) {
            return null;
        }
        $public = config('yrby.reverb_url');
        if (! $public) {
            $options = $settings['options'] ?? [];
            $scheme = $options['scheme'] ?? 'https';

            return [
                'key' => $settings['key'],
                'host' => $options['host'] ?? null,
                'port' => (int) ($options['port'] ?? ($scheme === 'https' ? 443 : 80)),
                'scheme' => $scheme,
            ];
        }
        $url = parse_url($public);
        $scheme = $url['scheme'] ?? 'http';
        $connection = [
            'key' => $settings['key'],
            'host' => $url['host'] ?? $public,
            'port' => (int) ($url['port'] ?? ($scheme === 'https' ? 443 : 80)),
            'scheme' => $scheme,
        ];
        $path = rtrim($url['path'] ?? '', '/');

        return $path === '' ? $connection : [...$connection, 'path' => $path];
    }

    /**
     * The Pusher protocol's proof that the app let this socket into this
     * channel: the app key, and the socket and channel signed with the
     * app's secret. It is what Laravel's /broadcasting/auth answers for a
     * channel in the app's own list.
     */
    public static function sign(array $settings, string $socket, string $channel): string
    {
        $signature = hash_hmac('sha256', "{$socket}:private-{$channel}", $settings['secret']);

        return "{$settings['key']}:{$signature}";
    }

    /** Send a frame to everyone on the channel except the socket that made it. */
    public static function relay(string $channel, string $encoded, ?string $socket): void
    {
        if (strlen($encoded) <= self::MAX_PART_CHARS) {
            self::send($channel, 'update', ['update' => $encoded], $socket);

            return;
        }
        // Reverb refuses a publish over its request size limit, so a large
        // change goes out in parts and the browser puts them back together.
        $parts = str_split($encoded, self::MAX_PART_CHARS);
        $id = bin2hex(random_bytes(8));
        foreach ($parts as $index => $data) {
            self::send($channel, 'update-part', ['id' => $id, 'index' => $index, 'count' => count($parts), 'data' => $data], $socket);
        }
    }

    private static function send(string $channel, string $event, array $payload, ?string $socket): void
    {
        if ($socket !== null) {
            $payload['socket'] = $socket;
        }
        Broadcast::connection()->broadcast([new PrivateChannel($channel)], $event, $payload);
    }
}
