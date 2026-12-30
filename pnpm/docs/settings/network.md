---
id: network
title: "Network & Request Settings"
sidebar_label: "Network & requests"
---

## Network settings

### httpsProxy

* Default: **null**
* Type: **url**

A proxy to use for outgoing HTTPS requests. If `httpsProxy` is unset, pnpm uses
the legacy `proxy` setting, then the `HTTPS_PROXY` or `https_proxy` environment
variable.

If your proxy URL contains a username and password, make sure to URL-encode them.
For instance:

```yaml title="pnpm-workspace.yaml"
httpsProxy: "https://use%21r:pas%2As@my.proxy:1234/foo"
```

Do not encode the colon (`:`) between the username and password.

An empty value reads as unset. If neither `httpsProxy` nor `proxy` is configured, a shell that exports `HTTPS_PROXY=` disables the proxy. A `false` or `null` value in `pnpm-workspace.yaml` or the `.npmrc` also reads as unset, so pnpm still falls back to `proxy` and the environment. To turn proxying off, set `proxy` to `false`. On the command line, `false` and `null` are ordinary host names, since a flag carries its value verbatim.

### httpProxy

* Default: **null**
* Type: **url**

A proxy to use for outgoing HTTP requests. If `httpProxy` is unset, pnpm uses
the proxy resolved for [`httpsProxy`](#httpsproxy), then the `HTTP_PROXY` or
`http_proxy` environment variable, then `PROXY` or `proxy`.

Empty, `false`, and `null` values behave as described for [`httpsProxy`](#httpsproxy).

The `.npmrc` also supports npm's legacy `proxy` setting, which is used as the fallback for both `https-proxy` and `http-proxy`. An empty `proxy=` reads as unset, so it does not suppress the `HTTPS_PROXY` environment variable. `proxy=false` (or `proxy: false` in `pnpm-workspace.yaml`) turns proxying off.

### noProxy

* Default: **null**
* Type: **String**

A comma-separated string of domain extensions that a proxy should not be used for.
If `noProxy` is unset, pnpm uses `noproxy`, then the `NO_PROXY` or `no_proxy`
environment variable.

An entry may be written with or without a leading dot: both `npmjs.org` and `.npmjs.org` bypass the proxy for the domain itself and for its subdomains.

Empty, `false`, and `null` values behave as described for [`httpsProxy`](#httpsproxy).

### localAddress

* Default: **undefined**
* Type: **IP Address**

The IP address of the local interface to use when making connections to the npm
registry.

Pass `--local-address <ip>` on the command line to set this value.

### maxsockets

* Default: **unset**
* Type: **Number**

The maximum number of connections to use per origin (protocol/host/port combination).
When unset, connections through a proxy are limited to 50 per origin, and direct
connections are bounded only by [`networkConcurrency`](#networkconcurrency). Set `0` to remove the limit for proxied connections too.

`maxSockets` is accepted as an alias. Both spellings are read from
`pnpm-workspace.yaml`, the global configuration file, the environment, and the
command line, in that increasing order of precedence, so a value passed on the
command line wins even when the two sides spelled the setting differently.

### strictSsl

* Default: **true**
* Type: **Boolean**

Whether or not to do SSL key validation when making requests to the registry via
HTTPS.

Use `--strict-ssl` to enable validation or `--no-strict-ssl` to disable it.

### userAgent

* Default: `pnpm/<version> npm/? node/? <platform> <arch>`
* Type: **String**

The value of the `User-Agent` header that pnpm sends with every request to the registry.

## Request settings

### gitShallowHosts

* Default: **['github.com', 'gist.github.com', 'gitlab.com', 'bitbucket.com', 'bitbucket.org']**
* Type: **string[]**

When fetching dependencies that are Git repositories, if the host is listed in this setting, pnpm will use shallow cloning to fetch only the needed commit, not all the history.

### networkConcurrency

* Default: **auto (workers × 3 clamped to 64-96)**
* Type: **Number**

Controls the maximum number of HTTP(S) requests to process simultaneously.

pnpm selects a value between 64 and 96 based on the number of workers, which is the available parallelism minus one (networkConcurrency = clamp(workers × 3, 64, 96)). Set this value explicitly to override the automatic scaling.

If a request times out while other requests to the same host are still in flight, pnpm lowers the limit for that host to one request for the rest of the command. Requests that are already running finish first. Requests to other hosts keep the full limit. Requests sent through the same proxy count as one host.

To limit requests to one registry, set [`networkConcurrency`](../registries.md#networkconcurrency) on its entry in the `registries` setting.

### fetch

* Default: **unset**
* Type: **Object**

Groups the settings for retries, timeouts, and slow-request warnings.

```yaml
fetch:
  retries:
    max: 3
    maxDelay: 2min
  timeout: 2min
  warn:
    slowRequest: 30s
    slowDownload: 100KiB/s
```

To set only the number of retries, use `retries: 3`.

| Field | Flat setting |
| --- | --- |
| `retries.max` | [`fetchRetries`](#fetchretries) |
| `retries.factor` | [`fetchRetryFactor`](#fetchretryfactor) |
| `retries.minDelay` | [`fetchRetryMintimeout`](#fetchretrymintimeout) |
| `retries.maxDelay` | [`fetchRetryMaxtimeout`](#fetchretrymaxtimeout) |
| `timeout` | [`fetchTimeout`](#fetchtimeout) |
| `warn.slowRequest` | [`fetchWarnTimeoutMs`](#fetchwarntimeoutms) |
| `warn.slowDownload` | [`fetchMinSpeedKiBps`](#fetchminspeedkibps) |

`timeout`, `warn.slowRequest`, and the delay fields accept a whole number of milliseconds, or a whole number followed by `ms`, `s`, `m`, `min`, `h`, or `d`.

`warn.slowDownload` accepts a whole number of KiB/s, or a whole number followed by `KiB/s` or `MiB/s`.

pnpm does not read `fetch` from environment variables. Use the variable of the flat setting, such as `PNPM_CONFIG_FETCH_TIMEOUT`.

Each field takes precedence over its flat setting in the same file. If you use included files, keep both spellings of a setting in the same file.

Keep the flat settings until every contributor and CI job uses a pnpm version that supports `fetch`. Older versions ignore the group.

### fetchRetries

* Default: **2**
* Type: **Number**

How many times to retry if pnpm fails to fetch from the registry.

### fetchRetryFactor

* Default: **4**
* Type: **Number**

pnpm multiplies the base delay by this factor for each subsequent retry. With the defaults, pnpm waits 500 to 1000 ms before the first retry and 2 to 4 seconds before the second.

### fetchRetryMintimeout

* Default: **500 ms**
* Type: **Number**

The base delay before the first retry, in milliseconds. To spread out requests from different clients, pnpm adds a random delay of up to the current base delay on each retry.

### fetchRetryMaxtimeout

* Default: **60000 (1 minute)**
* Type: **Number**

The longest wait before any retry, in milliseconds. When a registry responds with HTTP 429 or 503, pnpm uses the longer of the base delay and `Retry-After` before adding the random delay. The limit applies to the total wait. The header can specify seconds or an HTTP date.

### fetchTimeout

* Default: **60000 (1 minute)**
* Type: **Number**

How long an HTTP request may go without making progress. The clock is reset on every chunk pnpm receives, so a large tarball on a slow connection is not cut off while data is still arriving; a stalled request is.

Before v12.4.0, this bounded the whole request, which meant the value had to be large enough to download the largest package over the slowest connection you cared about.

### fetchWarnTimeoutMs

* Default: **10000 ms (10 seconds)**
* Type: **Number**

A warning message is displayed if a metadata request to the registry takes longer than the specified threshold (in milliseconds).

### fetchMinSpeedKiBps

* Default: **50 KiB/s**
* Type: **Number**

A warning message is displayed if the download speed of a tarball from the registry falls below the specified threshold (in KiB/s).

### maxTarballUnpackedSize

Added in: v12.15.0

* Default: **4294967296 (4 GiB)**
* Type: **Number**

The most bytes the files of one package may unpack to. A package whose files total more fails to install. A package from a [tar registry](../registries.md#tar-registries) is also held to its `dist.unpackedSize`.

pnpm checks this as it decodes a tarball, before it can verify the tarball's hash, so a hostile registry cannot make it write more than this much.
