// The only module feature code imports UI from. Swap the implementation behind
// these names (or theme/theme.json) to change the look without touching features.
//
// Importing it also starts the appearance (dark by default, then the saved
// preference) before the app's first frame: see ./appearance. The chosen
// JSON theme is applied the same way: see ./themes.
export * from "./appearance";
export * from "./themes";
export * from "./themeEditor";
export * from "./panels";
export * from "./resize";
import "./fonts/InterVariable.ttf";
export * from "./primitives";
export * from "./chrome";
export * from "./IconPicker";
export * from "./media";
export * from "./chat";
export * from "./agentAvatar";
export * from "./messageDelete";
export type { Space, Tone } from "./tokens";
export * from "./settings";
export { ConnectionItem, MoreMenu, ProblemNote } from "./providers";
export type { ConnectionTag, MoreMenuItem } from "./providers";
export * from "./modelPicker";
export * from "./composerPolicyTrigger";
export { CopyBlock, RunnerInstall } from "./runnerInstall";
export * from "./folderBrowser";
export { isTitleCase, sentence, titleCase } from "./titleCase";
