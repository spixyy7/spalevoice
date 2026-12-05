/**
 * Lets the tests import the app's TypeScript directly.
 *
 * Node strips the types itself, so there is no build step between changing a
 * file and knowing whether it still works. Two things still need help:
 *
 *   · TypeScript writes relative imports without an extension and Node's
 *     resolver wants one;
 *   · main-process modules import `electron`, which does not exist outside it.
 *
 * Import this module for its side effect BEFORE dynamically importing anything
 * under src/ — hooks have to be registered before the resolution happens, and a
 * static `import` would be hoisted above them.
 */

import { registerHooks } from 'node:module';

const ELECTRON_STUB =
  'data:text/javascript,export const app={getPath:()=>".",getAppPath:()=>".",isPackaged:false};'
  + 'export const shell={openExternal(){}};export const ipcMain={handle(){},on(){}};';

registerHooks({
  resolve(specifier, context, next) {
    if (specifier === 'electron') return { url: ELECTRON_STUB, shortCircuit: true };
    // Only the extensionless relative case is rewritten, so a genuine
    // missing-module error still reads as one.
    if (specifier.startsWith('.') && !/\.[a-z]+$/i.test(specifier)) {
      return next(`${specifier}.ts`, context);
    }
    return next(specifier, context);
  },
});
