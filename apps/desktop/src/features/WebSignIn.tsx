import { signal } from "nsh";
import { webNotSecure, webOrigin } from "../platform";
import { connect, connectError, connectRefused, status } from "../store";
import { clearWebToken, keepWebToken, readWebToken } from "../webSession";
import { Action, Banner, Column, Field, FormRow, Label, MetroMark, Row, Surface, Toggle } from "../ui";

/** Shown under the token field on the web app. */
export const WEB_TOKEN_HINT = "Kept in this tab until you sign out or close it.";
export const WEB_TOKEN_HINT_REMEMBERED = "Kept in this browser until you sign out.";
/** Plain HTTP to a host that isn't loopback or Tailscale: the browser chose it, the page only says so. */
export const WEB_NOT_SECURE = "Not secure: this page uses plain HTTP, so your token crosses the network unencrypted. Ask your operator for an HTTPS address.";

let pageLoad = true;

/**
 * Signs in to the server that served this page, with the same token as the
 * desktop app. There is no server to choose: the page's origin is the
 * server. A token kept in this tab (or browser) signs in at once on load.
 */
export function WebSignIn() {
  const origin = webOrigin();
  const token = signal("");
  const kept = readWebToken();
  const remember = signal(kept?.remember ?? false);
  const busy = () => status().phase === "connecting";
  /** A network error with a kept token: offer to try it again. */
  const retryable = signal(false);

  const signIn = async (value: string, keep: boolean) => {
    if (!origin || busy()) return;
    retryable.set(false);
    const ok = await connect(origin, value, { remember: false });
    if (ok) {
      keepWebToken(value.trim(), keep);
      token.set("");
      return;
    }
    token.set("");
    // Keep a kept token through an outage; drop one the server refused.
    if (readWebToken()?.token === value) {
      if (connectRefused) clearWebToken();
      else retryable.set(true);
    }
  };

  if (kept) {
    if (pageLoad && !connectError()) void signIn(kept.token, kept.remember);
    // The session ended with an error (the token was refused or revoked).
    else if (connectError()) clearWebToken();
  }
  pageLoad = false;

  return (
    <Surface variant="panel" grow testID="connect-screen">
      <Column align="center" justify="center" pad={6} grow>
        <Surface variant="dialog" pad={6} gap={4}>
          <Column gap={3}>
            <MetroMark size="lg" />
            <Label variant="title" heading>Sign in to Metro</Label>
          </Column>

          <If when={!origin}>
            <Banner variant="inline" tone="danger" testID="web-origin-error"
              message="This page's address couldn't be read, so Metro can't tell which server to sign in to. Reload the page." />
          </If>

          <If when={webNotSecure(origin)}>
            <Banner variant="inline" tone="warning" testID="web-not-secure" title="Not secure" message={WEB_NOT_SECURE.replace(/^Not secure: /, "")} />
          </If>

          <FormRow label="Access token" hint={remember() ? WEB_TOKEN_HINT_REMEMBERED : WEB_TOKEN_HINT}>
            <Field
              testID="access-token"
              accessibilityLabel="Access token"
              value={token()}
              onChange={token.set}
              placeholder="Paste your bearer token"
              masked
              autoFocus
              disabled={busy()}
              onSubmit={() => void signIn(token(), remember())}
            />
          </FormRow>

          <Toggle testID="web-remember" label="Remember on this browser" showLabel checked={remember()} onChange={remember.set} disabled={busy()} />

          <If when={connectError()}>
            {(message) => (
              <Banner variant="inline" tone="danger" testID="connect-error" message={message()}
                action={retryable() ? <Action label="Try again" variant="secondary" compact
                  onPress={() => { const k = readWebToken(); if (k) void signIn(k.token, k.remember); }} /> : undefined} />
            )}
          </If>

          <Row justify="end">
            <Action testID="connect" label="Sign in" busyLabel="Signing in…" busy={busy()} variant="primary"
              disabled={!origin} onPress={() => void signIn(token(), remember())} />
          </Row>
        </Surface>
      </Column>
    </Surface>
  );
}
