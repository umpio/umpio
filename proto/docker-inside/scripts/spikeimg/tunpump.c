// tunpump listen|connect PATH: attach tun0 (IFF_TUN | IFF_NO_PI, no other ioctl) and pump its
// packets to and from a SOCK_SEQPACKET unix socket, one packet per message. Spike only.
#include <fcntl.h>
#include <linux/if.h>
#include <linux/if_tun.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

static int tun, sock;

static void *tun_to_sock(void *arg) {
  (void)arg;
  char b[65536];
  for (;;) {
    ssize_t n = read(tun, b, sizeof b);
    if (n <= 0) { perror("read tun"); exit(1); }
    if (send(sock, b, (size_t)n, 0) < 0) { perror("send"); exit(2); }
  }
}

int main(int argc, char **argv) {
  if (argc != 3) { fprintf(stderr, "usage: tunpump listen|connect PATH\n"); return 64; }
  tun = open("/dev/net/tun", O_RDWR);
  if (tun < 0) { perror("open /dev/net/tun"); return 1; }
  struct ifreq ifr;
  memset(&ifr, 0, sizeof ifr);
  ifr.ifr_flags = IFF_TUN | IFF_NO_PI;
  strncpy(ifr.ifr_name, "tun0", IFNAMSIZ - 1);
  if (ioctl(tun, TUNSETIFF, &ifr) < 0) { perror("TUNSETIFF"); return 1; }
  struct sockaddr_un a;
  memset(&a, 0, sizeof a);
  a.sun_family = AF_UNIX;
  strncpy(a.sun_path, argv[2], sizeof a.sun_path - 1);
  int s = socket(AF_UNIX, SOCK_SEQPACKET, 0);
  if (strcmp(argv[1], "listen") == 0) {
    unlink(argv[2]);
    if (bind(s, (struct sockaddr *)&a, sizeof a) < 0) { perror("bind"); return 1; }
    chmod(argv[2], 0666);
    listen(s, 1);
    fprintf(stderr, "listening\n");
    sock = accept(s, NULL, NULL);
  } else {
    int tries = 0;
    while (connect(s, (struct sockaddr *)&a, sizeof a) < 0) {
      if (++tries == 1 || tries % 10 == 0) perror("connect");
      sleep(1);
    }
    sock = s;
  }
  fprintf(stderr, "linked\n");
  pthread_t t;
  pthread_create(&t, NULL, tun_to_sock, NULL);
  char b[65536];
  for (;;) {
    ssize_t n = recv(sock, b, sizeof b, 0);
    if (n <= 0) { perror("recv"); exit(3); }
    if (write(tun, b, (size_t)n) < 0) perror("write tun");
  }
}
