// SPDX-License-Identifier: MPL-2.0

#define _GNU_SOURCE

#include <fcntl.h>
#include <sys/stat.h>
#include <sys/xattr.h>
#include <unistd.h>

#include "../../common/test.h"

#define TEST_FILE "/tmp/xattr_ctime"
#define XATTR_NAME "user.test"

FN_SETUP(prepare)
{
	int fd = CHECK(open(TEST_FILE, O_CREAT | O_WRONLY, 0644));
	CHECK(close(fd));
}
END_SETUP()

FN_TEST(setxattr_updates_ctime)
{
	struct stat st1, st2;

	TEST_SUCC(stat(TEST_FILE, &st1));
	sleep(1);
	TEST_SUCC(setxattr(TEST_FILE, XATTR_NAME, "v", 1, 0));
	TEST_RES(stat(TEST_FILE, &st2), st2.st_ctime > st1.st_ctime);
}
END_TEST()

FN_TEST(removexattr_updates_ctime)
{
	struct stat st1, st2;

	TEST_SUCC(stat(TEST_FILE, &st1));
	sleep(1);
	TEST_SUCC(removexattr(TEST_FILE, XATTR_NAME));
	TEST_RES(stat(TEST_FILE, &st2), st2.st_ctime > st1.st_ctime);
}
END_TEST()

FN_SETUP(cleanup)
{
	CHECK(unlink(TEST_FILE));
}
END_SETUP()
