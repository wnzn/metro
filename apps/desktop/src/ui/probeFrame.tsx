import { View, WebView } from "nsh";
import type { WebViewNavigation, WebViewRef } from "nsh";

/**
 * A real web view nobody sees: 1 point, transparent, behind everything,
 * hidden from assistive technology and input. It loads only `about:blank`
 * (no network) in a private session; the feature uses it to check what
 * this computer's web view can do.
 */
export function ProbeFrame(props: {
  viewRef: (node: WebViewRef) => void; onLoad: (e: WebViewNavigation) => void;
  onMessage: (data: string) => void; testID?: string;
}) {
  return (
    <View class="pointer-events-none" accessibilityElementsHidden testID={props.testID}
      style={{ position: "fixed", left: -64, top: 0, width: 1, height: 1, opacity: 0, zIndex: -1 }}>
      <WebView class="flex-1" src="about:blank" incognito scrollable={false} ref={props.viewRef}
        onLoad={props.onLoad} onMessage={e => props.onMessage(e.data)} accessibilityElementsHidden />
    </View>
  );
}
