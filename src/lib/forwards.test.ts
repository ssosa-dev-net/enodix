// Reading where a forward's connections go from its spec, IPv6 included.

import { expect, test } from "vitest";
import {
  connectionsText,
  forwardTarget,
  type ForwardStatus,
} from "./forwards.svelte";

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

test("a remote forward says how many connections it carries", () => {
  const remote = (connections?: number): ForwardStatus => ({
    name: "web",
    spec: "R 8080:127.0.0.1:80",
    lastFailure: null,
    connections,
    state: "listening",
    address: "127.0.0.1",
    port: 8080,
  });
  expect(connectionsText(remote(0))).toBe("0 connections open");
  expect(connectionsText(remote(1))).toBe("1 connection open");
  expect(connectionsText(remote(16))).toBe("16 connections open");
  expect(connectionsText(remote())).toBeNull();
});
