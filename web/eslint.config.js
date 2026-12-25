import hooks from "eslint-plugin-react-hooks";
import tseslint from "typescript-eslint";

export default tseslint.config(
  { ignores: ["src/theme/built", "src/generated"] },
  tseslint.configs.strict,
  hooks.configs.flat.recommended,
);
