/* SPDX-License-Identifier: MPL-2.0 */

#define _GNU_SOURCE

#include <fcntl.h>
#include <sys/mount.h>
#include <sys/stat.h>
#include <unistd.h>

#include "../../common/test.h"

#define TRUNCATE_FILE "/exfat/aster_resize_truncate"
#define APPEND_FILE "/exfat/aster_resize_append"
#define DIRECT_FILE "/exfat/aster_resize_direct"
#define IO_SIZE 4096

static void create_file(const char *path)
{
	int fd = CHECK(open(path, O_WRONLY | O_CREAT | O_TRUNC, 0644));
	CHECK_WITH(write(fd, "abc", 3), _ret == 3);
	CHECK(close(fd));
}

FN_SETUP(create_and_remount)
{
	create_file(TRUNCATE_FILE);
	create_file(APPEND_FILE);
	create_file(DIRECT_FILE);

	CHECK(umount("/exfat"));
	CHECK(mount("/dev/vdb", "/exfat", "exfat", 0, NULL));
}
END_SETUP()

FN_TEST(truncate_to_unaligned_size)
{
	TEST_SUCC(truncate(TRUNCATE_FILE, 2));
}
END_TEST()

FN_TEST(append)
{
	struct stat st;
	int fd;

	fd = TEST_SUCC(open(APPEND_FILE, O_WRONLY | O_APPEND));
	TEST_RES(write(fd, "d", 1), _ret == 1);
	TEST_SUCC(close(fd));
	TEST_RES(stat(APPEND_FILE, &st), st.st_size == 4);
}
END_TEST()

FN_TEST(direct_write_past_eof)
{
	static char buf[IO_SIZE] __attribute__((aligned(IO_SIZE)));
	struct stat st;
	int fd;

	fd = TEST_SUCC(open(DIRECT_FILE, O_WRONLY | O_DIRECT));
	TEST_RES(pwrite(fd, buf, IO_SIZE, IO_SIZE), _ret == IO_SIZE);
	TEST_SUCC(close(fd));
	TEST_RES(stat(DIRECT_FILE, &st), st.st_size == 2 * IO_SIZE);
}
END_TEST()

FN_SETUP(cleanup)
{
	CHECK(unlink(TRUNCATE_FILE));
	CHECK(unlink(APPEND_FILE));
	CHECK(unlink(DIRECT_FILE));
}
END_SETUP()
