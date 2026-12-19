import type { Handle } from '@sveltejs/kit';
import { randomBytes } from 'node:crypto';
import { sessionCookie, validSession } from '../scripts/location.mjs';

export const handle: Handle = async ({event,resolve}) => {
  const existing = event.cookies.get(sessionCookie);
  const session = validSession(existing) ? existing! : randomBytes(32).toString('hex');
  if (existing !== session) {
    event.cookies.set(sessionCookie,session,{path:'/',httpOnly:true,sameSite:'strict',secure:event.url.protocol==='https:',maxAge:86400});
  }
  event.locals.session = session;
  const response = await resolve(event);
  if (event.url.pathname.startsWith('/api/')) response.headers.set('cache-control','no-store');
  return response;
};