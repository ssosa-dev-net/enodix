// Reading where a forward's connections go from its spec, IPv6 included.

import { expect, test } from "vitest";
import { forwardTarget } from "./forwards.svelte";

test("the target of local and remote forwards, IPv6 without brackets", () => {
  expect(forwardTarget("L 8443:10.0.0.1:443")).toEqual({
    host: "10.0.0.1",
    port: 443,
  });
  expect(forwardTarget("R 8080:127.0.0.1:80")).toEqual({
    host: "127.0.0.1",
    port: 80,
  });
  expect(forwardTarget("L [::1]:8080:[2001:db8::1]:80")).toEqual({
    host: "2001:db8::1",
    port: 80,
  });
  expect(forwardTarget("R *:9445:files.example:445")).toEqual({
    host: "files.example",
    port: 445,
  });
});

test("a dynamic forward has no target", () => {
  expect(forwardTarget("D 1080")).toBeNull();
  expect(forwardTarget("D [::1]:1080")).toBeNull();
});
