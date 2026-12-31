// Runs inside the iOS application on the simulator, which has no network of its own to switch off: refuses everything that would reach another machine, and writes a line for each to the file that PARITY_NETWORK names. The first line shows that it watches.
#include <Network/Network.h>
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netdb.h>
#include <netinet/in.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

static int told = -1;

__attribute__((constructor)) static void watch(void) {
  const char *path = getenv("PARITY_NETWORK");
  told = path == NULL ? -1 : open(path, O_WRONLY | O_CREAT | O_APPEND, 0644);
  if (told < 0) abort();
  dprintf(told, "watching\n");
}

// Whether an address belongs to another machine. The others are those of the machine itself and of the system's own services.
static bool outside(const struct sockaddr *address) {
  if (address == NULL) return false;
  if (address->sa_family == AF_INET) {
    return ntohl(((const struct sockaddr_in *)address)->sin_addr.s_addr) >> 24 != 127;
  }
  if (address->sa_family == AF_INET6) {
    return !IN6_IS_ADDR_LOOPBACK(&((const struct sockaddr_in6 *)address)->sin6_addr);
  }
  return false;
}

static bool refused(const char *call, const struct sockaddr *address) {
  if (!outside(address)) return false;
  dprintf(told, "%s\n", call);
  errno = ENETUNREACH;
  return true;
}

static int own_connect(int socket, const struct sockaddr *address, socklen_t length) {
  return refused("connect", address) ? -1 : connect(socket, address, length);
}

static int own_connectx(int socket, const sa_endpoints_t *ends, sae_associd_t association, unsigned int flags, const struct iovec *parts, unsigned int count, size_t *sent, sae_connid_t *connection) {
  return refused("connectx", ends->sae_dstaddr) ? -1 : connectx(socket, ends, association, flags, parts, count, sent, connection);
}

static ssize_t own_sendto(int socket, const void *content, size_t size, int flags, const struct sockaddr *address, socklen_t length) {
  return refused("sendto", address) ? -1 : sendto(socket, content, size, flags, address, length);
}

static ssize_t own_sendmsg(int socket, const struct msghdr *message, int flags) {
  return refused("sendmsg", message->msg_name) ? -1 : sendmsg(socket, message, flags);
}

static int own_getaddrinfo(const char *host, const char *service, const struct addrinfo *hints, struct addrinfo **found) {
  if (host == NULL || strcmp(host, "localhost") == 0) return getaddrinfo(host, service, hints, found);
  dprintf(told, "getaddrinfo %s\n", host);
  return EAI_NONAME;
}

// The system's own way to other machines, which URLSession takes, opens no socket in the application.
static void own_start(nw_connection_t connection) {
  dprintf(told, "nw_connection_start\n");
  nw_connection_cancel(connection);
}

#define INSTEAD(own, call) \
  __attribute__((used, section("__DATA,__interpose"))) static const struct { const void *with, *of; } instead_of_##call = {(const void *)own, (const void *)call};
INSTEAD(own_connect, connect)
INSTEAD(own_connectx, connectx)
INSTEAD(own_sendto, sendto)
INSTEAD(own_sendmsg, sendmsg)
INSTEAD(own_getaddrinfo, getaddrinfo)
INSTEAD(own_start, nw_connection_start)
