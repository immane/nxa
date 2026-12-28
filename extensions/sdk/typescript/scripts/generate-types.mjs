// Development-only schema compiler. The generated module is committed; the
// standard NXA distribution never runs or bundles this script.
import {readFileSync, writeFileSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import {resolve} from 'node:path';

const typescriptRoot = resolve(fileURLToPath(new URL('../', import.meta.url)));
const extensionsRoot = resolve(typescriptRoot, '../..');
const schemaPath = resolve(extensionsRoot, 'protocol/v1.schema.json');
const outputPath = resolve(typescriptRoot, 'protocol.generated.mts');

function type(schema, indent = '') {
  if (schema.$ref) return schema.$ref.replace('#/definitions/', '');
  if (Array.isArray(schema.enum)) return schema.enum.map(v => JSON.stringify(v)).join(' | ');
  if (Array.isArray(schema.oneOf)) return schema.oneOf.map(branch => type(branch, indent)).join(' | ');
  if (Array.isArray(schema.type)) return schema.type.map(t => type({...schema, type: t}, indent)).join(' | ');
  switch (schema.type) {
    case 'integer':
    case 'number': return 'number';
    case 'boolean': return 'boolean';
    case 'string': return 'string';
    case 'null': return 'null';
    case 'array': return `Array<${schema.items ? type(schema.items, indent) : 'unknown'}>`;
    case 'object': {
      const required = new Set(schema.required ?? []);
      const fields = Object.entries(schema.properties ?? {}).map(([key, value]) =>
        `${indent}  ${/^[A-Za-z_$][A-Za-z0-9_$]*$/.test(key) ? key : JSON.stringify(key)}${required.has(key) ? '' : '?'}: ${type(value, indent + '  ')};`);
      if (fields.length) return `{\n${fields.join('\n')}\n${indent}}`;
      return schema.additionalProperties === false ? 'Record<string, never>' : 'Record<string, unknown>';
    }
    default: throw new Error(`unsupported schema type: ${schema.type}`);
  }
}

export function generate() {
  const schema = JSON.parse(readFileSync(schemaPath, 'utf8'));
  if (schema.version !== 1 || !schema.definitions) throw new Error('unsupported schema');
  const definitions = schema.definitions;
  const lines = [
    '// Generated from ../../protocol/v1.schema.json by extensions/sdk/typescript/scripts/generate-types.mjs.',
    '// Do not edit; run `node extensions/sdk/typescript/scripts/generate-types.mjs` after schema changes.',
    `export const schemaVersion = ${schema.version} as const;`,
    `export const definitions = ${JSON.stringify(definitions, null, 2)} as const;`,
    '',
  ];
  for (const [name, definition] of Object.entries(definitions)) {
    if (!/^[A-Z][A-Za-z0-9]*$/.test(name)) throw new Error(`invalid definition name ${name}`);
    lines.push(`export type ${name} = ${type(definition)};`, '');
  }
  return lines.join('\n');
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const output = generate();
  if (process.argv.includes('--check')) {
    if (readFileSync(outputPath, 'utf8') !== output) {
      console.error('generated protocol types are stale');
      process.exit(1);
    }
  } else {
    writeFileSync(outputPath, output);
  }
}
