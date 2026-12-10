import React from "react";
import { createRoot } from "react-dom/client";
import "@cloudscape-design/global-styles/index.css";

// This entry is bundled inside the pinned Simulator console source tree.
import { LocaleProvider } from "../src/i18n.jsx";
import LambdaView from "../src/lambda.jsx";
import { consoleRequest } from "./console-mailbox.mjs";

export function mountPracticeConsole(container, vm, onBlockedAction, request = consoleRequest(vm)) {
  const root = createRoot(container);
  root.render(
    React.createElement(
      LocaleProvider,
      null,
      React.createElement(LambdaView, {
        region: "ap-northeast-1",
        request,
        onSaving: () => {},
        onIAM: onBlockedAction,
      }),
    ),
  );
  return () => root.unmount();
}
