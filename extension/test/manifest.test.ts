import { describe, expect, it } from 'vitest';
import { manifest } from '../src/manifest';

describe('manifest', () => {
  it('lets Firefox reach a Haul server on plain HTTP', () => {
    // Firefox's default policy for Manifest V3 has `upgrade-insecure-requests`: requests to
    // `http://raspberrypi:8080` would go out as HTTPS and fail ("not reachable").
    const csp = manifest('firefox', '1.0.0').content_security_policy?.extension_pages;
    expect(csp).toBe("script-src 'self'");
    expect(csp).not.toContain('upgrade-insecure-requests');
  });

  it('keeps Chrome on its own default, which has no such upgrade', () => {
    const chrome = manifest('chrome', '1.0.0');
    expect(chrome).not.toHaveProperty('content_security_policy');
    expect(chrome.background).toEqual({ service_worker: 'background.js', type: 'module' });
  });

  it('carries the version it is given', () => {
    expect(manifest('firefox', '0.2.3').version).toBe('0.2.3');
  });
});
