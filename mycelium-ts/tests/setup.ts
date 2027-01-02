/**
 * The mocks of these tests stand in for one route each and count what they are asked, so a client here does not first ask which
 * API the node speaks. `api_generation.test.ts` and the live suites do.
 */
import { resetLooks } from "../src/version";

beforeEach(() => {
  const path = expect.getState().testPath ?? "";
  resetLooks(!/[\\/]live[\\/]|api_generation/.test(path));
});
