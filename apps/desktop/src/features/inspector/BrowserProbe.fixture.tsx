import "../../../App";
import { setWebViewForTests } from "./state";

// The headless host cannot load a native page. Exercise Metro's real
// browser chrome, slot layout and tab state without making web requests.
setWebViewForTests(true);
