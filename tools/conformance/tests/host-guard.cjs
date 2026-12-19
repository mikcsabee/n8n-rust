// Preloaded only by the disposable self-hosted export check.
const { Socket } = require('node:net');
const connect = Socket.prototype.connect;
Socket.prototype.connect = function (...args) {
  const first = Array.isArray(args[0]) ? args[0][0] : args[0];
  const host = typeof first === 'object' ? first.host : args[1];
  if (!['localhost', '127.0.0.1', '::1'].includes(host)) {
    throw new Error('External connection denied during export check');
  }
  return Reflect.apply(connect, this, args);
};
