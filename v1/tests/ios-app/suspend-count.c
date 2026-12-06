// Read-only host observation of the dedicated simulator process.
#include <mach/mach.h>
#include <stdio.h>
#include <stdlib.h>
int main(int argc, char **argv) {
    if (argc != 2) return 2;
    mach_port_t name;
    kern_return_t result = task_name_for_pid(mach_task_self(), atoi(argv[1]), &name);
    if (result) { fprintf(stderr, "task name: %s\n", mach_error_string(result)); return 2; }
    mach_task_basic_info_data_t info;
    mach_msg_type_number_t count = MACH_TASK_BASIC_INFO_COUNT;
    result = task_info(name, MACH_TASK_BASIC_INFO, (task_info_t)&info, &count);
    mach_port_deallocate(mach_task_self(), name);
    if (result) { fprintf(stderr, "task info: %s\n", mach_error_string(result)); return 2; }
    printf("%d\n", info.suspend_count);
}
