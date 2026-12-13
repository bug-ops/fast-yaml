// Compiled by declarations.spec.ts as a consumer with `isolatedModules`; never executed.
import { FileErrorKind, lint, parseParallelAsync, Schema, Severity, safeDump } from '../index';

export const runtimeEnums = [FileErrorKind.Io, Schema.SafeSchema, Severity.Warning];

export async function parallelDocumentCount(): Promise<number> {
  const documents = await parseParallelAsync('---\na: 1\n');
  return documents.length;
}

lint('a: 1', {
  rules: {
    'lint-directive': 'disable',
    'quoted-strings': { 'quote-type': 'consistent' },
    braces: { forbid: 'no' },
    truthy: 'eRRor',
    colons: 'DISABLE',
  },
});

safeDump({ a: 1 }, { indent: 2 });

// @ts-expect-error -- removed option
safeDump({ a: 1 }, { width: 80 });
// @ts-expect-error -- removed option
safeDump({ a: 1 }, { allowUnicode: true });
// @ts-expect-error -- not a severity
lint('a: 1', { rules: { truthy: 'loud' } });
