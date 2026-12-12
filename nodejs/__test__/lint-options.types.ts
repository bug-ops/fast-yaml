import { lint } from '../index';

lint('a: 1', {
  rules: {
    indentation: { spaces: 4, 'indent-sequences': 'consistent', 'check-multi-line-strings': true },
    anchors: {
      'forbid-unused-anchors': true,
      'forbid-duplicated-anchors': false,
      'forbid-undeclared-aliases': true,
    },
    'key-ordering': { 'ignored-keys': ['ignored'] },
  },
});

lint('a: 1', {
  rules: {
    indentation: {
      // @ts-expect-error -- unsupported indentation mode
      spaces: 'invalid',
    },
  },
});
