// Match the app's Android history to mounted mail layers. Closing a nested
// dialog must leave the message and any underlying draft intact.
const stack: (() => void)[] = [];
let depth = $state(0);
export const mailLayers = {
  get depth() { return depth; },
  back() { stack.at(-1)?.(); },
};

export function mailLayer(open: () => boolean, close: () => void) {
  $effect(() => {
    if (!open()) return;
    stack.push(close);
    depth = stack.length;
    return () => {
      stack.splice(stack.lastIndexOf(close), 1);
      depth = stack.length;
    };
  });
}
