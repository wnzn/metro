// A recorder for tests: it "records" fixed bytes, and counts what it was asked.
import { setRecorderForTests } from "./voiceState";

setRecorderForTests(async () => ({
  stop: async () => ({ data: new Blob([new Uint8Array([79, 103, 103, 83, 1, 2, 3])], { type: "audio/webm" }), mime: "audio/webm" }),
  cancel: () => {},
}));
