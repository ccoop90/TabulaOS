# Remus privacy transport design

This is a proposed design, not an implemented privacy mode. Remus remains an
experimental app and must not be presented as providing anonymity.

The local SOCKS socket helper has been tested with a controlled loopback proxy
on both physical phones, including unresolved hostname forwarding and failure
without direct fallback. Each phone also established a certificate-verified
TLS connection to the public relay through its running Orbot proxy. These
checks do not prove anonymity or cover the app's normal traffic. An explicit
Orbot path in the automatic relay transport also exchanged authenticated test
messages using two temporary identities on each phone. A test between the two
phones failed with EOF; its original test identities appear to have been
identical. The test fixtures have been corrected and checked locally, but the
public-relay test was not retried. The Orbot path is not yet selected by the
app's UI, background services, or call paths.

## Selected behavior

- Use a separately installed Orbot, not a Tor binary bundled in Remus.
- Preserve the current relay protocol and approved-phone reservations for now.
  The relay will still see stable client and target identities.
- When Tor mode is selected, permit a non-Tor call only after an explicit
  per-call warning and consent on the device sending or receiving the call.
- Provide Wi-Fi Direct as an explicitly selected nearby connection.

## Tor mode

Persist the user's choice and display the selected transport and connection
state. Direct internet connections remain the default for existing users.
Enabling Tor mode must close existing direct sessions and restart background
workers under the new policy. A failure to load the policy must fail closed.

All internet paths must use the selected policy, including automatic and
legacy relay sessions, background message synchronization, incoming and
outgoing call alerts, and TURN credential refresh. Route Tor-mode TCP through
Orbot's local SOCKS proxy with remote hostname resolution. Preserve TLS
certificate and hostname verification. Do not retry directly if Orbot,
resolution, proxy negotiation, or TLS fails. Make the failure visible and
avoid background retries that use a different policy.

Orbot can stop independently, and an open local proxy port alone does not
prove that traffic is anonymous or that the Tor network is reachable. Explain
these limitations and do not claim that Tor hides the stable identities sent
to the relay. The relay's per-source capacity limits can affect Tor users who
share an exit address.

Current WebRTC media uses UDP TURN and is not carried through the SOCKS
connection. Before any incoming or outgoing internet call in Tor mode,
explicitly warn that call media uses a non-Tor network and may reveal the
client IP address to the TURN operator. Cancel means no call or non-Tor call
traffic. Consent is per call, not a persistent blanket permission. Background
alerts, notification actions, service-owned calls, retries, and screen
recreation must not bypass the consent gate. Do not label such calls anonymous.

## Relay metadata

The current relay needs stable public identities for pairing, authentication,
and protected listener capacity. It sees the target identity during pairing
and call-alert delivery, source IP addresses, activity timing and traffic
volume. Tor can conceal the original client IP from the relay but not those
identities. The relay sees contact authorization tokens and their count for
each listener registration, rather than a plaintext contact list.

Avoid writing untrusted exception messages to relay logs; retain an operation
and exception type for diagnostics. Review TURN, host and provider logging
and retention separately: a change to Remus's own logs does not control them.
Do not delete existing records without an explicit retention decision.
Reducing identity linkability requires a separately designed compatible
protocol and an alternative to identity-based reservations.

## Wi-Fi Direct

Discovery must be user initiated and permission denials visible. Android
requires nearby-device permission on current versions and location permission
on older supported versions; discovery can require location services.
Display the discovered device and require selection and operating-system
connection approval. Device names and Wi-Fi discovery activity can be visible
to nearby devices; do not describe this as anonymous.

After group formation, use the existing authenticated Remus connection with
the selected saved contact's identity. Wi-Fi Direct device selection alone
does not authenticate a contact. Restrict the socket to the resulting
peer-to-peer connection, set timeouts, handle disconnects and cleanup, and do
not silently fall back to the internet. Keep the existing shared-Wi-Fi and
relay paths unchanged unless explicitly selected.

## Remote invitations

The requested invitation expires after one hour or one successful redemption.
The recipient should first install the provided APK, then explicitly redeem
the public-key file and open it in Remus. A landing page and APK download must
not redeem the key: SMS previews and the installation process can request the
page before the recipient is ready. The bearer token should be in the link
fragment, not the HTTP request path or query, and sent to the server only on
an explicit redemption action over HTTPS.

The invitation store, authenticated relay protocol, and optional HTTPS
download endpoint have passed isolated tests on both phones. They are not
deployed or connected to the app's user interface. The store persists only a token hash and the public
identity in a private directory, enforces one use and a maximum one-hour
lifetime, applies storage quotas, and schedules expired-record cleanup.
The relay authenticates both the publisher and redeemer and can observe their
stable public identities and connection metadata. Strict single use means a
lost redemption response may require a new invitation.

Deploying this requires an HTTPS endpoint: the current relay host does not
have one listening on port 443. APK delivery also requires a deliberate
signing and update policy; the currently built debug APK is experimental.
The experimental website is disabled by default; it requires
`REMUS_INVITATION_DIR`, `REMUS_INVITATION_WEB_PORT`, and
`REMUS_INVITATION_APK` pointing to an existing APK. It uses the relay's TLS
certificate and binds to `127.0.0.1` unless `REMUS_INVITATION_WEB_BIND` is set.
It is not ready for public deployment: request timeouts, rate limiting, abuse
controls, browser behavior, and the final public HTTPS configuration need
verification. The app cannot yet create links or import these files.
The hosting provider can observe downloads and connections. A link cannot
delete SMS copies, downloaded files, or a saved key, and a remotely received
key must be verified through another trusted channel.

## Verification gates

- Test every internet entry point with a controlled proxy: unavailable proxy,
  DNS failure, TLS failure and policy changes must not cause direct fallback.
- On both physical phones, verify Orbot routing with a controlled endpoint;
  test proxy shutdown, background delivery, notifications, reconnects and
  calls, including both acceptance and cancellation of the warning.
- On both physical phones, exercise discovery permission, denial, connection,
  authenticated messaging, disconnection and reconnection over Wi-Fi Direct.
- Verify relay compatibility and reservation tests on an isolated local relay
  before considering production deployment. Do not load-test the shared relay.
- Document which traffic is and is not protected; no network anonymity claim
  follows merely from successful connectivity.
