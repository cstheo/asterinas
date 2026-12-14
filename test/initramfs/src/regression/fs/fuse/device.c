// SPDX-License-Identifier: MPL-2.0

#define _GNU_SOURCE

#include <poll.h>

#include "fuse_server.h"

#define UNSERVED_DIR "/tmp/fuse_unserved"

FN_TEST(unmounted_device)
{
	char buf[FUSE_MIN_READ_BUFFER];
	struct fuse_out_header out = { .len = sizeof(out), .unique = 2 };
	struct pollfd pfd = { .events = POLLIN | POLLOUT };

	pfd.fd = TEST_SUCC(open("/dev/fuse", O_RDWR));

	TEST_ERRNO(read(pfd.fd, buf, sizeof(buf)), EPERM);
	TEST_ERRNO(write(pfd.fd, &out, sizeof(out)), EPERM);
	TEST_RES(poll(&pfd, 1, 0), _ret == 1 && pfd.revents == POLLERR);

	TEST_SUCC(close(pfd.fd));
}
END_TEST()

FN_TEST(mount_options)
{
	char options[64];
	int fd;

	TEST_SUCC(mkdir(UNSERVED_DIR, 0755));

	TEST_ERRNO(mount("fuse", UNSERVED_DIR, "fuse", 0,
			 "rootmode=40000,user_id=0,group_id=0"),
		   EINVAL);

	fd = TEST_SUCC(open("/dev/null", O_RDWR));
	TEST_ERRNO(mount_fuse(fd, UNSERVED_DIR), EINVAL);
	TEST_SUCC(close(fd));
	TEST_ERRNO(mount_fuse(fd, UNSERVED_DIR), EINVAL);

	fd = TEST_SUCC(open("/dev/fuse", O_RDWR));
	snprintf(options, sizeof(options), "fd=%d,user_id=0,group_id=0", fd);
	TEST_ERRNO(mount("fuse", UNSERVED_DIR, "fuse", 0, options), EINVAL);
	snprintf(options, sizeof(options), "fd=%d,rootmode=40000", fd);
	TEST_ERRNO(mount("fuse", UNSERVED_DIR, "fuse", 0, options), EINVAL);
	snprintf(options, sizeof(options),
		 "fd=%d,rootmode=40000,user_id=0,group_id=0,unknown", fd);
	TEST_ERRNO(mount("fuse", UNSERVED_DIR, "fuse", 0, options), EINVAL);
	TEST_SUCC(close(fd));
}
END_TEST()

FN_TEST(unserved_mount)
{
	static char buf[MAX_REQUEST_SIZE];
	struct fuse_in_header *in = (void *)buf;
	struct pollfd pfd = { .events = POLLIN };
	struct stat stat_buf;

	pfd.fd = TEST_SUCC(open("/dev/fuse", O_RDWR | O_NONBLOCK));
	TEST_SUCC(mount_fuse(pfd.fd, UNSERVED_DIR));

	TEST_RES(poll(&pfd, 1, 0), _ret == 1 && pfd.revents == POLLIN);
	TEST_RES(read(pfd.fd, buf, sizeof(buf)),
		 _ret == in->len && in->opcode == FUSE_INIT);
	TEST_RES(poll(&pfd, 1, 0), _ret == 0);
	TEST_ERRNO(read(pfd.fd, buf, sizeof(buf)), EAGAIN);

	TEST_SUCC(close(pfd.fd));
	TEST_ERRNO(stat(UNSERVED_DIR, &stat_buf), ENOTCONN);

	TEST_SUCC(umount(UNSERVED_DIR));
	TEST_SUCC(rmdir(UNSERVED_DIR));
}
END_TEST()

FN_SETUP(start_fuse)
{
	start_fuse();
}
END_SETUP()

FN_TEST(mounted_device)
{
	char buf[FUSE_MIN_READ_BUFFER];
	struct fuse_out_header out = { .len = sizeof(out),
				       .unique = UINT32_MAX };
	struct pollfd pfd = { .fd = dev_fd, .events = POLLOUT };

	TEST_ERRNO(read(dev_fd, buf, sizeof(buf) - 1), EINVAL);
	TEST_ERRNO(write(dev_fd, &out, sizeof(out) - 1), EINVAL);
	TEST_ERRNO(write(dev_fd, &out, sizeof(out)), ENOENT);
	TEST_RES(poll(&pfd, 1, 0), _ret == 1 && pfd.revents == POLLOUT);

	out.len = sizeof(out) + 1;
	TEST_ERRNO(write(dev_fd, &out, sizeof(out)), EINVAL);
	out.len = sizeof(out);
	out.error = 1;
	TEST_ERRNO(write(dev_fd, &out, sizeof(out)), EINVAL);
}
END_TEST()

FN_TEST(served_mount)
{
	struct stat stat_buf;

	TEST_RES(stat(MOUNT_DIR, &stat_buf),
		 stat_buf.st_mode == (S_IFDIR | 0755) &&
			 stat_buf.st_ino == FUSE_ROOT_ID);
	TEST_ERRNO(stat(MOUNT_DIR "/missing", &stat_buf), ENOENT);
}
END_TEST()

FN_TEST(unmount)
{
	static char buf[MAX_REQUEST_SIZE];
	struct fuse_out_header out = { .len = sizeof(out), .unique = 2 };
	struct pollfd pfd = { .events = POLLIN | POLLOUT };

	pfd.fd = TEST_SUCC(dup(dev_fd));
	TEST_SUCC(stop_fuse());

	TEST_ERRNO(read(pfd.fd, buf, sizeof(buf)), ENODEV);
	TEST_ERRNO(read(pfd.fd, buf, 1), EINVAL);
	TEST_ERRNO(write(pfd.fd, &out, sizeof(out)), ENOENT);
	TEST_RES(poll(&pfd, 1, 0), _ret == 1 && pfd.revents == POLLERR);

	TEST_SUCC(close(pfd.fd));
}
END_TEST()
