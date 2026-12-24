import assert from 'node:assert/strict';
import test from 'node:test';
import { seasonalTheme } from '../lib/seasonal-theme.js';

test('Christmas spans local midnight on December 20 through January 7 inclusive', () => {
  assert.equal(seasonalTheme(new Date(2026, 11, 19, 23, 59)), 'default');
  assert.equal(seasonalTheme(new Date(2026, 11, 20)), 'christmas');
  assert.equal(seasonalTheme(new Date(2027, 0, 7, 23, 59)), 'christmas');
  assert.equal(seasonalTheme(new Date(2027, 0, 8)), 'default');
  assert.equal(seasonalTheme(new Date(2027, 6, 1)), 'default');
  assert.equal(seasonalTheme(new Date(2027, 11, 31)), 'christmas');
});
