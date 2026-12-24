import assert from 'node:assert/strict';
import test from 'node:test';
import { seasonalTheme } from '../lib/seasonal-theme.js';

test('Christmas spans local midnight on December 24 through January 7 inclusive', () => {
  assert.equal(seasonalTheme(new Date(2026, 11, 23, 23, 59)), 'default');
  assert.equal(seasonalTheme(new Date(2026, 11, 24)), 'christmas');
  assert.equal(seasonalTheme(new Date(2027, 0, 7, 23, 59)), 'christmas');
  assert.equal(seasonalTheme(new Date(2027, 0, 8)), 'default');
  assert.equal(seasonalTheme(new Date(2027, 6, 1)), 'default');
  assert.equal(seasonalTheme(new Date(2027, 11, 31)), 'christmas');
});
