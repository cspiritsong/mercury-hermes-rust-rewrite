# Text that differs from the upstream SDK

This file is generated from the comparison. It lists each change in full. Nothing is left out.

Classes that Mercury does not make, so they have no text to compare: ['hermes_sdk.middleware.Next']

## Docstrings: 19

### `hermes_sdk.middleware.ModelRequest`

```diff
- Editable model fields only. Transport options and clients stay in Hermes.
+ Editable model fields only. Transport options and clients stay in Mercury.

  `base_url` identifies a local model route, without credentials, query or fragment.
  Remote routes have no visible URL.
```

### `hermes_sdk.middleware.ReplaceRequest`

```diff
  Replace the visible model fields while retaining private transport options.

  On a local model route, `extra_headers` may add `x-initiator` (`user` or `agent`),
  `x-hermes-request-id` (this API request ID), `x-<router>-client` (`hermes`) or
  `x-<router>-session-id` (this session ID). The plugin's own `x-<namespace>-client`,
  `-session`, `-turn` and `-request-id` tags may replace stale values when the new
- values match Hermes's current attribution. Other existing headers take precedence.
+ values match Mercury's current attribution. Other existing headers take precedence.
```

### `hermes_sdk.models.CallUsage`

```diff
- The tokens one model call used, as Hermes counted them for pricing.
+ The tokens one model call used, as Mercury counted them for pricing.

  `input_tokens` excludes cached reads and writes. `reported` is the usage object the provider's
  reply carried, as plain data (a client may add its own fields there, such as a native cost).
```

### `hermes_sdk.models.ProviderRow`

```diff
- A model provider the profile can use now: Hermes' own or a plugin's with credentials present, or
+ A model provider the profile can use now: Mercury's own or a plugin's with credentials present, or
  a custom endpoint (`custom` True, `base_url` set without credentials, query or fragment).
```

### `hermes_sdk.models.UsageCost`

```diff
- The price of one model call: Hermes' own, or the one a `ModelProvider.usage_cost` hook returns.
+ The price of one model call: Mercury's own, or the one a `ModelProvider.usage_cost` hook returns.

  `amount_usd` is None when the price is unknown; `included` is a subscription route with no
- per-call invoice. `label` is the text Hermes shows (`~$0.0046`, `included`, `n/a`). `notes` say
+ per-call invoice. `label` is the text Mercury shows (`~$0.0046`, `included`, `n/a`). `notes` say
  what the amount is not (`not subscription invoice`).
```

### `hermes_sdk.platform.Platform`

```diff
  Declare a gateway transport for one profile.

  `available` checks dependencies with zero arguments or the plugin's services.
- `create` builds a new `PlatformAdapter` for each gateway adapter. Hermes passes it
+ `create` builds a new `PlatformAdapter` for each gateway adapter. Mercury passes it
  `dispatch` and `report_failure` on every connect; both stop working once that
  connection ends. Set `cards` when `send` renders approval and clarification buttons.

  `access_policy` drops inbound messages that the platform's `dm_policy`, `group_policy`,
  `allow_from` and `group_allow_from` settings refuse, before the gateway's own
  allowlists run. A missing policy means `pairing`. An `open` policy needs
  `GATEWAY_ALLOW_ALL_USERS` or `<NAME>_ALLOW_ALL_USERS`, or the gateway refuses to start.
  `streaming_voice` plays spoken replies while they are generated; `create` must then
  return a `VoiceTransport`.
```

### `hermes_sdk.services.BackendInfo`

```diff
- One selectable backend of a family: Hermes' own or an enabled plugin's.
+ One selectable backend of a family: Mercury's own or an enabled plugin's.

  `available` False carries the `reason` it cannot run (the user-facing fix). `route_keys` are a
  delegation backend's own route-entry keys an editor may write.
```

### `hermes_sdk.services.Completion`

```diff
  One structured answer. `data` is the parsed JSON value when the answer is one, else None.

- `provider` and `model` name the route that answered. `cost` is Hermes' price for the call.
+ `provider` and `model` name the route that answered. `cost` is Mercury's price for the call.
```

### `hermes_sdk.services.CronJob`

```diff
  A scheduled job this plugin created, as the serving profile stores it now.

- `schedule` is the form Hermes displays (`every 30m`, `0 9 * * *`). `state` is `scheduled`,
+ `schedule` is the form Mercury displays (`every 30m`, `0 9 * * *`). `state` is `scheduled`,
  `paused`, `completed` or `error`. Times are ISO 8601 in the profile's time zone.
```

### `hermes_sdk.services.HttpResponse`

```diff
- The server's answer. Hermes replaces a credential it attached with `[REDACTED]`.
+ The server's answer. Mercury replaces a credential it attached with `[REDACTED]`.
```

### `hermes_sdk.services.McpResult`

```diff
- One MCP tool answer. `ok` False carries the error Hermes or the server reported.
+ One MCP tool answer. `ok` False carries the error Mercury or the server reported.

  `structured` is the tool's `structuredContent` when it sent one. `truncated` marks an answer
  cut at 64 KB.
```

### `hermes_sdk.services.SessionService`

```diff
  The session a call serves: its identity, workspace and chat.

- Every chat operation reaches only this session, as Hermes bound it for the current call.
+ Every chat operation reaches only this session, as Mercury bound it for the current call.
```

### `hermes_sdk.snapshots.ModelOutput`

```diff
- The assistant reply before Hermes stores it for the turn.
+ The assistant reply before Mercury stores it for the turn.
```

### `hermes_sdk.surface.ApprovalRequest`

```diff
- Redacted display text and the scopes Hermes permits for this request.
+ Redacted display text and the scopes Mercury permits for this request.
```

### `hermes_sdk.models.ModelFacts` (protocol)

```diff
- What Hermes knows about models in this profile, for a plugin's own pickers and checks.
+ What Mercury knows about models in this profile, for a plugin's own pickers and checks.

  Every answer is read now and never includes a credential.
```

### `hermes_sdk.services.CronService` (protocol)

```diff
  Scheduled jobs of the serving profile that this plugin created.

- Jobs run through the profile's scheduler like `hermes cron` jobs, with the same prompt checks
+ Jobs run through the profile's scheduler like `/cron` jobs, with the same prompt checks
  and scheduler registration. Another plugin's or the user's job reads as unknown: changing one
  raises `LookupError`. A refused value raises `ValueError` before anything is saved.
```

### `hermes_sdk.services.HostSettings` (protocol)

```diff
- Hermes' own choices in the serving profile, read-only, from a list Hermes keeps.
+ Mercury's own choices in the serving profile, read-only, from a list Mercury keeps.
```

### `hermes_sdk.services.HttpService` (protocol)

```diff
- Requests Hermes sends for this plugin under the active profile's network policy.
+ Requests Mercury sends for this plugin under the active profile's network policy.
```

### `hermes_sdk.services.OAuthService` (protocol)

```diff
  Sign-ins for the OAuth clients this plugin declares under `oauth:` in `plugin.yaml`.

- Hermes runs the browser sign-in, stores the grant in the active profile, refreshes it under a
+ Mercury runs the browser sign-in, stores the grant in the active profile, refreshes it under a
  lock and attaches the token to requests for the declared hosts. The plugin never receives a
  token. Each call raises `OAuthError` when it cannot complete.
```

## Parameter names of `MemoryProvider`: 0

| Method | Upstream | Mercury |
|---|---|---|
