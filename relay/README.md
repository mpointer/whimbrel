# Whimbrel MCP relay

The relay lets a cloud app such as claude.ai reach the Whimbrel app on your own computer, without opening a port on your home network. Your computer dials out to the relay and keeps that connection open. When the cloud app connects, the relay passes the traffic down the open connection.

This guide is for people who want to run their own relay.

## What the relay can and cannot see

The cloud app's connection is TLS from the cloud app to your computer. The relay does not end it.

- The relay reads one thing from a new public connection: the server name (SNI) in the first TLS message. That name is `<label>.mcp.<your domain>`, and it tells the relay which computer to send the connection to.
- After that, the relay copies encrypted bytes in both directions. It holds no key that can decrypt them, so it cannot read requests, answers or tokens.
- The relay also sees the sender's IP address and how many bytes move, and it uses both for rate limits.
- The relay never holds a certificate for the label names. At start, it refuses a control certificate that names the label domain, anything under it, or a wildcard that covers it.

Computers prove who they are with a signed ticket from the Whimbrel Worker. The relay holds only the public key, so it can check tickets but cannot make them.

## Settings

The relay reads its settings from environment variables.

| Variable | Default | Meaning |
|---|---|---|
| `RELAY_PUBLIC_ADDR` | `0.0.0.0:443` | Where cloud app TLS connections arrive. |
| `RELAY_CONTROL_ADDR` | `0.0.0.0:8443` | Where computers open their tunnels. |
| `RELAY_DOMAIN` | `mcp.whimbrelapp.com` | Labels are `<label>.<RELAY_DOMAIN>`. |
| `RELAY_TICKET_PUBLIC_KEY` | none, required | Base64 of the 32-byte Ed25519 public key that signs tickets. |
| `RELAY_CONTROL_CERT` | none, required | Path to a PEM certificate chain for the control address. |
| `RELAY_CONTROL_KEY` | none, required | Path to the PEM private key for that certificate. |
| `RELAY_PROXY_PROTOCOL` | off | Set to `1` to expect a PROXY protocol v2 header first on the public and the control address. |

Set `RELAY_PROXY_PROTOCOL=1` only when both ports are reachable through the proxy alone. The relay trusts the header from any sender. It applies to both the public and the control address, and the relay counts each computer by the address in the header.

## The ticket key pair

Tickets are signed with an Ed25519 key. You need one key pair:

- The private key stays with the Worker that issues tickets. It is stored as the Worker secret named `MCP_RELAY_TICKET_SIGNING_KEY`, as base64 of the raw 32-byte Ed25519 seed. Never put it on the relay.
- The public key goes to the relay as `RELAY_TICKET_PUBLIC_KEY`, as base64 of the 32 raw bytes.

Generate the pair yourself and keep the private half out of the repository and out of shell history. Do not reuse a key from an example.

## DNS records

For the default domain, create two records in your DNS provider. Both must be DNS only. If you use Cloudflare, turn the proxy (orange cloud) off, because the relay needs the raw TLS connection.

- `*.mcp.whimbrelapp.com` points at the relay's address. This covers every label.
- `relay.whimbrelapp.com` points at the same address. Computers connect to `relay.whimbrelapp.com:8443`.

For your own domain, replace `whimbrelapp.com` with it and set `RELAY_DOMAIN` to `mcp.<your domain>`.

## The control certificate

The control address needs a certificate for `relay.<your domain>`. It must not cover `*.mcp.<your domain>` or any name under it. Use any certificate authority you like. A zone-scoped DNS API token lets you get one with a DNS challenge.

## Deploy on Fly.io

These steps are for a person to run. The build needs the `core/` folder, so run every command from the repository root.

1. Create the app, using a name of your own, and put that name in `relay/fly.toml`:

   ```
   fly apps create <app name>
   ```

2. Set the secrets. The two certificate values are the base64 of the PEM files, because Fly writes each secret to a file at start:

   ```
   fly secrets set --config relay/fly.toml \
     RELAY_TICKET_PUBLIC_KEY=<base64 public key> \
     RELAY_CONTROL_CERT_B64="$(base64 < relay.crt)" \
     RELAY_CONTROL_KEY_B64="$(base64 < relay.key)"
   ```

3. Deploy. `--ha=false` keeps it to one machine, since Fly otherwise starts a spare on the first deploy:

   ```
   fly deploy --config relay/fly.toml --dockerfile relay/Dockerfile --ha=false .
   ```

4. Allocate addresses. Raw TCP ports without a TLS handler need a dedicated IPv4 address, because a shared one will not route them. Fly charges a monthly fee for it. Also allocate an IPv6 address:

   ```
   fly ips allocate-v4 --config relay/fly.toml
   fly ips allocate-v6 --config relay/fly.toml
   ```

5. Point the two DNS records at those addresses (`fly ips list`).

The app has two services. Port 443 goes to the relay's public port and port 8443 to the control port. Both use the `proxy_proto` handler and neither uses Fly TLS, because the relay ends the control TLS itself. The machine never stops on its own, since a stopped machine drops every tunnel.

The relay runs as a single machine because tunnel state lives in memory. Running more machines needs shared state first.

To renew the control certificate, run `fly secrets set` again with the new files. That restarts the machine and drops open tunnels. Computers reconnect on their own.

## Run it without Fly

Build and run the image anywhere:

```
docker build -f relay/Dockerfile -t whimbrel-relay .
```

Set the variables above, mount the certificate and key, and publish the two ports. Leave `RELAY_PROXY_PROTOCOL` off unless a proxy in front sends the PROXY v2 header on both ports.

## Tests

```
cargo test --manifest-path relay/Cargo.toml
```
