// The code samples of codeBlock.fixture.tsx and its test: one block per language.

export const FENCES: [string, string][] = [
  ["rust", "fn main() {\n    let n: u32 = 42; // answer\n    println!(\"hello {n}\");\n}"],
  ["ts", "export const add = (a: number, b: number): number => a + b; // sum\nconst s = \"text\";"],
  ["json", "{\n  \"name\": \"metro\",\n  \"version\": 1,\n  \"ok\": true,\n  \"tags\": [\"a\", null]\n}"],
  ["bash", "#!/bin/sh\nfor f in *.rs; do echo \"$f\" | wc -l; done # count"],
  ["python", "def greet(name: str) -> str:\n    # say hi\n    return f\"hi {name}\" + str(7)"],
  ["no-such-language", "plain text, 12 and \"quotes\""],
];
